//! Tests of the suite itself, against the reference fake in `fake/`.
//! Conformance of a real runner is run by that runner, never here.

mod account_route;
mod adopt_import;
mod adopt_open;
mod attachments_retention;
mod billing_owner;
mod cache_policy;
mod compaction_change;
mod fake;
mod fixture_admission;
mod follows_folder;
mod host_start;
mod keep_warm;
mod kept_items;
mod on_spend_limit;
mod plan_mid_run_apply;
mod plan_view;
mod refusal_causes;
mod reply_method;
mod rich_ui_fixture;
mod sealed_first;
mod session_class;
mod session_hold;
mod session_outline;
mod spend_check_wait;
mod spend_declined;
mod spending_key;
mod spending_unsettled;
mod subscribe_lanes;
mod tool_result_program_data_native;
mod turn_end_stamp;
mod turn_end_word;
mod wait_for_account;

const HEAD_SELECTION_CASES: &[&str] = &[
    "head_selection_absent_preserves_choice",
    "head_selection_plan_tier",
    "head_selection_send_overrides",
    "head_selection_unsupported_tier",
    "head_selection_unsupported_model",
    "head_selection_immediate_head",
    "head_selection_unchanged_after_host_switch",
];

#[test]
fn head_selection_refresh_specs_require_plans_and_session_change() {
    for spec in CASES
        .iter()
        .filter(|spec| spec.name.starts_with("head_selection_"))
    {
        assert!(
            spec.requires.contains(&Capability::Plans),
            "{} needs plans",
            spec.name
        );
        assert!(
            spec.requires.contains(&Capability::SessionChange),
            "{} needs session_change",
            spec.name
        );
    }
}

#[tokio::test]
async fn head_selection_without_session_change_is_inapplicable() {
    let mut subject = head_selection_subject(None);
    subject.capabilities.remove(&Capability::SessionChange);
    let report = run(&subject).await;
    for name in HEAD_SELECTION_CASES {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
            "{name}: {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn head_selection_omitted_tier_faulty_runner_fails_by_name() {
    let report = run(&head_selection_subject(Some("keep_fast_omitted"))).await;
    let name = "head_selection_absent_preserves_choice";
    let reason = failed(&report, name);
    eprintln!("FAIL {name} (keep_fast_omitted): {reason}");
    assert_none_failed_but(&report, &[name]);
}

fn head_selection_subject(defect: Option<&'static str>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        head_selection: defect,
        ..Defects::default()
    });
    subject.capabilities.extend([
        Capability::HeadSelection,
        Capability::ServiceTier,
        Capability::Plans,
        Capability::SessionChange,
        Capability::RunUsage,
    ]);
    subject
}

#[tokio::test]
async fn head_selection_faithful_runner_passes() {
    let report = run(&head_selection_subject(None)).await;
    for name in HEAD_SELECTION_CASES {
        assert_passed(&report, name);
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn head_selection_faulty_runners_fail_by_name() {
    for (mode, name) in [
        ("absent_clears", "head_selection_absent_preserves_choice"),
        ("ignore_tier", "head_selection_plan_tier"),
        ("plan_wins", "head_selection_send_overrides"),
        ("accept_tier", "head_selection_unsupported_tier"),
        ("accept_model", "head_selection_unsupported_model"),
        ("late_head", "head_selection_immediate_head"),
        (
            "unchanged_overrides",
            "head_selection_unchanged_after_host_switch",
        ),
    ] {
        let report = run(&head_selection_subject(Some(mode))).await;
        let reason = failed(&report, name);
        eprintln!("FAIL {name} ({mode}): {reason}");
        assert_none_failed_but(&report, &[name]);
    }
}

#[tokio::test]
async fn head_selection_missing_group_and_hooks_are_inapplicable() {
    for subject in [
        FakeSubject::new(Defects::default()),
        head_selection_subject(Some("no_fixture")),
    ] {
        let report = run(&subject).await;
        for name in HEAD_SELECTION_CASES {
            assert!(
                matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
                "{}",
                report.render()
            );
        }
    }
    let report = run(&head_selection_subject(Some("no_switch"))).await;
    assert!(matches!(
        report.outcome("head_selection_unchanged_after_host_switch"),
        Some(CaseOutcome::Inapplicable { .. })
    ));
    let mut subject = head_selection_subject(None);
    subject.capabilities.remove(&Capability::RunUsage);
    let report = run(&subject).await;
    for name in ["head_selection_plan_tier", "head_selection_send_overrides"] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn head_selection_standard_only_runner_needs_no_service_tier_group() {
    let mut subject = head_selection_subject(None);
    subject.capabilities.remove(&Capability::ServiceTier);
    let report = run(&subject).await;
    for name in [
        "head_selection_immediate_head",
        "head_selection_unsupported_model",
        "head_selection_unchanged_after_host_switch",
    ] {
        assert_passed(&report, name);
    }
    for name in [
        "head_selection_plan_tier",
        "head_selection_send_overrides",
        "head_selection_unsupported_tier",
        "head_selection_absent_preserves_choice",
    ] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
            "{}",
            report.render()
        );
    }
}

fn frozen_plan_subject(defect: Option<&'static str>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        frozen_plan_senders_accepted: defect,
        ..Defects::default()
    });
    subject.capabilities.extend([
        Capability::Plans,
        Capability::DeliveryOrder,
        Capability::SessionChange,
    ]);
    subject
}

#[tokio::test]
async fn frozen_plan_senders_faithful_runner_passes() {
    let report = run(&frozen_plan_subject(None)).await;
    assert_feature_passed(&report, "frozen_plan_senders_send_refused");
    assert_feature_passed(&report, "frozen_plan_senders_refresh_refused");
}

#[tokio::test]
async fn frozen_plan_senders_accepting_fakes_fail_by_case_name() {
    for (defect, name) in [
        ("send", "frozen_plan_senders_send_refused"),
        ("refresh", "frozen_plan_senders_refresh_refused"),
    ] {
        let report = run(&frozen_plan_subject(Some(defect))).await;
        let reason = failed(&report, name);
        assert!(reason.contains("not refused"), "{name}: {reason}");
        assert!(report.render().contains(&format!("FAIL {name}")));
    }
}

#[tokio::test]
async fn frozen_plan_senders_missing_flow_hook_is_inapplicable_by_name() {
    let mut subject = frozen_plan_subject(None);
    subject.defects.flow_start_hook_unavailable = true;
    let report = run(&subject).await;
    for name in [
        "frozen_plan_senders_send_refused",
        "frozen_plan_senders_refresh_refused",
    ] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn frozen_plan_senders_write_before_refusal_fakes_fail_by_case_name() {
    for (defect, name) in [
        ("send_write", "frozen_plan_senders_send_refused"),
        ("refresh_write", "frozen_plan_senders_refresh_refused"),
    ] {
        let report = run(&frozen_plan_subject(Some(defect))).await;
        let reason = failed(&report, name);
        assert!(reason.contains("head or history"), "{name}: {reason}");
        assert!(report.render().contains(&format!("FAIL {name}")));
    }
}

#[tokio::test(start_paused = true)]
async fn retention_honoured_accepts_another_placeholder_identity() {
    let mut subject = FakeSubject::new(Defects {
        alternate_empty_identity: true,
        ..Defects::default()
    });
    subject.enable_retention();
    let report = run(&subject).await;
    assert_feature_passed(&report, "retention_honoured");
}

#[tokio::test(start_paused = true)]
async fn retention_honoured_rejects_disagreeing_placeholder_identities() {
    let mut subject = FakeSubject::new(Defects {
        empty_identity_disagrees: true,
        ..Defects::default()
    });
    subject.enable_retention();
    let report = run(&subject).await;
    let reason = failed(&report, "retention_honoured");
    assert!(reason.contains("never-written"), "{reason}");
}

#[tokio::test]
async fn scoped_session_start_owner_only_accepts_owner_guard() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    assert_passed(&report, "scoped_session_start_owner_only");
}

#[tokio::test]
async fn scoped_session_start_owner_only_rejects_carrier_admission_by_name() {
    let report = run(&FakeSubject::new(Defects {
        scoped_start_admits_carrier: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "scoped_session_start_owner_only");
    assert!(reason.contains("not refused"), "{reason}");
    assert!(report
        .render()
        .contains("FAIL scoped_session_start_owner_only"));
}

#[tokio::test]
async fn scoped_session_start_owner_only_without_hook_is_inapplicable() {
    let report = run(&FakeSubject::new(Defects {
        scoped_start_hook_unavailable: true,
        ..Defects::default()
    }))
    .await;
    assert!(
        matches!(
            report.outcome("scoped_session_start_owner_only"),
            Some(CaseOutcome::Inapplicable { .. })
        ),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn scoped_session_start_owner_only_rejects_written_refusal_by_name() {
    let report = run(&FakeSubject::new(Defects {
        scoped_start_writes_before_refusal: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "scoped_session_start_owner_only");
    assert!(reason.contains("visible session"), "{reason}");
    assert!(report
        .render()
        .contains("FAIL scoped_session_start_owner_only"));
}

#[tokio::test]
async fn display_whole_keeps_fixture_within_result_limit() {
    let report = run(&displaying(Defects::default())).await;
    assert_passed(&report, "display_without_limits_is_whole");
}

#[tokio::test]
async fn mode3_read_and_run_contracts_accept_a_faithful_runner() {
    let mut subject = declaring(Capability::SendStatus, Defects::default());
    subject.capabilities.insert(Capability::Plans);
    let report = run(&subject).await;
    for name in [
        "history_version_on_read_pages",
        "stale_read_cursor_history_changed",
        "read_from_ordinal_zero",
        "incarnation_on_every_page",
        "route_decision_id_fixed_per_run",
        "send_status_both_names",
        "tool_result_too_large_is_error",
        "tool_result_too_large_not_repeated",
        "compaction_item_preset_required",
        "read_below_host_marker",
    ] {
        assert_passed(&report, name);
    }
}

macro_rules! mode3_fault {
    ($test:ident, $field:ident, $case:literal) => {
        #[tokio::test]
        async fn $test() {
            let mut subject = declaring(
                Capability::SendStatus,
                Defects {
                    $field: true,
                    ..Defects::default()
                },
            );
            subject.capabilities.insert(Capability::Plans);
            let report = run(&subject).await;
            assert!(
                matches!(report.outcome($case), Some(CaseOutcome::Failed { .. })),
                "{}",
                report.render()
            );
            assert!(
                report.render().contains(concat!("FAIL ", $case)),
                "{}",
                report.render()
            );
        }
    };
}

#[tokio::test]
async fn mode3_uses_seeded_route_decision_fixture() {
    let subject = declaring(Capability::SendStatus, Defects::default());
    let report = run(&subject).await;
    assert_passed(&report, "route_decision_id_fixed_per_run");
    assert_eq!(
        subject
            .route_decision_fixture_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the routing case must obtain its decision from the adapter"
    );
}

#[tokio::test]
async fn mode3_fake_decisions_allow_keyed_replay_and_new_interrupt() {
    use cortexkit_role_llm_runner::{ops, send::SendReply};
    use cortexkit_role_llm_runner_conformance::{
        harness::Harness, LlmRunnerSubject, Reply, RunnerRoute, Script, ScriptedPart, ScriptedTurn,
    };
    use serde_json::json;

    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.insert(Capability::Interrupt);
    let root = tempfile::tempdir().unwrap();
    let handle = subject.spawn(root.path()).await.unwrap();
    let session = "decision-replay";
    subject
        .install_script(
            session,
            Script {
                turns: (0..3)
                    .map(|_| ScriptedTurn::new(vec![ScriptedPart::Text("answer".into())]))
                    .collect(),
            },
        )
        .await
        .unwrap();
    let route = subject
        .session_route(&handle, session, &subject.owner_stamp())
        .await
        .unwrap();
    let mut first = serde_json::Value::Object(subject.send_fields(session, true));
    first["prompt"] = json!("first");
    first["send_id"] = json!("first-send");
    first["route_decision_id"] = json!("decision-a");
    let Reply::Response(first_body) = route
        .request(ops::SESSION_SEND, first.clone())
        .await
        .unwrap()
    else {
        panic!("first run was refused");
    };
    let first_reply: SendReply = serde_json::from_value(first_body).unwrap();

    subject.hold_next_model_step(session).await.unwrap();
    let second = route
        .request(
            ops::SESSION_SEND,
            json!({
                "prompt":"second", "send_id":"second-send", "route_decision_id":"decision-b"
            }),
        )
        .await
        .unwrap();
    assert!(matches!(second, Reply::Response(_)), "{second:?}");
    subject.await_model_step(session).await.unwrap();

    let replay = route.request(ops::SESSION_SEND, first).await.unwrap();
    let Reply::Response(replay_body) = replay else {
        panic!("keyed replay was refused: {replay:?}");
    };
    let replay_reply: SendReply = serde_json::from_value(replay_body).unwrap();
    assert_eq!(replay_reply.run_id, first_reply.run_id);

    let interrupt = route.request(ops::SESSION_SEND, json!({
        "prompt":"interrupt", "send_id":"interrupt-send", "delivery":"interrupt", "route_decision_id":"decision-c"
    })).await.unwrap();
    assert!(matches!(interrupt, Reply::Response(_)), "{interrupt:?}");
    let _ = subject.release_model_step(session).await;
}
mode3_fault!(
    mode3_rejects_missing_read_history_version,
    missing_history_version,
    "history_version_on_read_pages"
);
mode3_fault!(
    mode3_rejects_stale_cursor_success,
    stale_cursor_accepted,
    "stale_read_cursor_history_changed"
);
mode3_fault!(
    mode3_rejects_skipping_the_first_entry_at_zero,
    zero_skips_first,
    "read_from_ordinal_zero"
);
mode3_fault!(
    mode3_rejects_missing_incarnation,
    missing_incarnation,
    "incarnation_on_every_page"
);
mode3_fault!(
    mode3_rejects_a_joining_decision_change,
    decision_change_accepted,
    "route_decision_id_fixed_per_run"
);
mode3_fault!(
    mode3_rejects_missing_canonical_send_status,
    canonical_send_status_missing,
    "send_status_both_names"
);
mode3_fault!(
    mode3_rejects_truncating_provider_output,
    oversized_result_truncated,
    "tool_result_too_large_is_error"
);
mode3_fault!(
    mode3_rejects_redispatching_an_oversized_call,
    oversized_result_repeated,
    "tool_result_too_large_not_repeated"
);
mode3_fault!(
    mode3_rejects_missing_compaction_preset,
    compaction_preset_missing_accepted,
    "compaction_item_preset_required"
);
mode3_fault!(
    mode3_rejects_marker_limited_reads,
    marker_hides_reads,
    "read_below_host_marker"
);

#[tokio::test]
async fn mode3_user_commands_are_bound_only_by_the_route() {
    assert_passed(
        &run(&command_subject(None)).await,
        "user_commands_without_session_ref",
    );
    let report = run(&command_subject(Some("session_ref_required"))).await;
    assert!(
        matches!(
            report.outcome("user_commands_without_session_ref"),
            Some(CaseOutcome::Failed { .. })
        ),
        "{}",
        report.render()
    );
    assert!(report
        .render()
        .contains("FAIL user_commands_without_session_ref"));
}
mod cleared_ride;
mod finish_reason;
mod message_marks;
mod message_senders;
mod notice_keep;
mod notices;
mod sender_attribution;
mod step_limits;
mod step_refs;
mod subscribe_resume;
mod tag_read;

fn head_error_subject(defects: fake::Defects) -> fake::FakeSubject {
    let mut subject = declaring(Capability::RunStatus, defects);
    subject.advertise_status = true;
    subject
}

#[tokio::test]
async fn head_last_run_error_correct_runner_passes() {
    let report = run(&head_error_subject(Defects::default())).await;
    for name in cases_of(&["head_last_run_error_"]) {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn head_last_run_error_correct_omitting_runner_is_inapplicable() {
    let report = run(&head_error_subject(Defects {
        head_error_omitted: true,
        ..Defects::default()
    }))
    .await;
    for name in cases_of(&["head_last_run_error_"]) {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason == "runner does not report head.last_run_error"),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn head_last_run_error_without_fixture_completed_error_fails_by_name() {
    let mut subject = head_error_subject(Defects {
        head_error_on_completed: true,
        ..Defects::default()
    });
    subject.model_failure_fixture = false;
    let report = run(&subject).await;
    let name = "head_last_run_error_only_on_error";
    let reason = failed(&report, name);
    assert!(
        reason.contains("non-error state") && reason.contains("completed"),
        "{reason}"
    );
    assert_eq!(
        report.outcome("head_last_run_error_requires_last_run_state"),
        Some(&CaseOutcome::Passed)
    );
    assert!(
        matches!(report.outcome("head_last_run_error_matches_run_status"), Some(CaseOutcome::Inapplicable { reason }) if reason == "adapter cannot script a terminal model failure")
    );
    assert_none_failed_but(&report, &[name]);
}

#[tokio::test]
async fn head_last_run_error_without_fixture_fresh_error_fails_by_name() {
    let mut subject = head_error_subject(Defects {
        head_error_on_fresh: true,
        ..Defects::default()
    });
    subject.model_failure_fixture = false;
    let report = run(&subject).await;
    let name = "head_last_run_error_requires_last_run_state";
    let reason = failed(&report, name);
    assert!(reason.contains("without last_run_state"), "{reason}");
    assert_eq!(
        report.outcome("head_last_run_error_only_on_error"),
        Some(&CaseOutcome::Passed)
    );
    assert!(
        matches!(report.outcome("head_last_run_error_matches_run_status"), Some(CaseOutcome::Inapplicable { reason }) if reason == "adapter cannot script a terminal model failure")
    );
    assert_none_failed_but(&report, &[name]);
}

#[tokio::test]
async fn head_last_run_error_without_fixture_or_status_is_inapplicable_when_absent() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.model_failure_fixture = false;
    let report = run(&subject).await;
    for name in [
        "head_last_run_error_only_on_error",
        "head_last_run_error_requires_last_run_state",
    ] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason == "runner does not report head.last_run_error"),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

async fn head_error_defect(defects: Defects, failing: &str, text: &str) {
    let report = run(&head_error_subject(defects)).await;
    let reason = failed(&report, failing);
    println!("{failing}: {reason}");
    assert!(reason.contains(text), "{reason}");
    for name in cases_of(&["head_last_run_error_"]) {
        if name != failing {
            assert_eq!(
                report.outcome(name),
                Some(&CaseOutcome::Passed),
                "{name}\n{}",
                report.render()
            );
        }
    }
    if defects.head_error_on_paused || defects.head_error_without_state {
        let agreement = failed(&report, "run_awaits_same_run_agrees");
        assert!(
            agreement.contains(if defects.head_error_without_state {
                "head omitted last_run_state"
            } else {
                "head and run.status disagree"
            }),
            "{agreement}"
        );
        assert_none_failed_but(&report, &[failing, "run_awaits_same_run_agrees"]);
    } else {
        assert_none_failed_but(&report, &[failing]);
    }
}

#[tokio::test]
async fn head_last_run_error_on_paused_also_fails_awaits_agreement() {
    head_error_defect(
        Defects {
            head_error_on_paused: true,
            ..Defects::default()
        },
        "head_last_run_error_only_on_error",
        "non-error state",
    )
    .await;
}

#[tokio::test]
async fn head_last_run_error_rounded_fraction_fails_only_status_case() {
    head_error_defect(
        Defects {
            head_error_retry_rounded: true,
            ..Defects::default()
        },
        "head_last_run_error_matches_run_status",
        "differs from run.status",
    )
    .await;
}

#[tokio::test]
async fn head_last_run_error_wrong_class_fails_only_status_case() {
    head_error_defect(
        Defects {
            head_error_class_wrong: true,
            ..Defects::default()
        },
        "head_last_run_error_matches_run_status",
        "differs from run.status",
    )
    .await;
}

#[tokio::test]
async fn head_last_run_error_wrong_provider_code_fails_only_status_case() {
    head_error_defect(
        Defects {
            head_error_provider_code_wrong: true,
            ..Defects::default()
        },
        "head_last_run_error_matches_run_status",
        "differs from run.status",
    )
    .await;
}

#[tokio::test]
async fn head_last_run_error_wrong_cause_fails_only_status_case() {
    head_error_defect(
        Defects {
            head_error_cause_wrong: true,
            ..Defects::default()
        },
        "head_last_run_error_matches_run_status",
        "differs from run.status",
    )
    .await;
}

#[tokio::test]
async fn head_last_run_error_without_provider_code_passes() {
    let report = run(&head_error_subject(Defects {
        head_error_provider_code_omitted: true,
        ..Defects::default()
    }))
    .await;
    for name in cases_of(&["head_last_run_error_"]) {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn head_last_run_error_wrong_reset_fails_only_status_case() {
    head_error_defect(
        Defects {
            head_error_reset_wrong: true,
            ..Defects::default()
        },
        "head_last_run_error_matches_run_status",
        "differs from run.status",
    )
    .await;
}

#[tokio::test]
async fn head_last_run_error_without_state_also_fails_awaits_agreement() {
    head_error_defect(
        Defects {
            head_error_without_state: true,
            ..Defects::default()
        },
        "head_last_run_error_requires_last_run_state",
        "without last_run_state",
    )
    .await;
}

fn held_call_subject(defects: fake::Defects) -> fake::FakeSubject {
    let mut subject = fake::FakeSubject::new(defects);
    subject.held_calls_group = true;
    subject.advertise_status = true;
    subject.capabilities.insert(Capability::RunStatus);
    subject
}

#[tokio::test]
async fn held_calls_faithful_runner_passes_all_cases() {
    let report = run(&held_call_subject(Defects::default())).await;
    for name in cases_of(&["held_calls_"]) {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn held_calls_never_listed_fails_listing_and_status_event_cases() {
    let report = run(&held_call_subject(Defects {
        held_calls_never_listed: true,
        ..Defects::default()
    }))
    .await;
    let name = "held_calls_lists_waiting_call";
    let reason = failed(&report, name);
    println!("{name}: {reason}");
    assert!(reason.contains("never listed"), "{reason}");
    let event_case = "held_calls_status_event_matches_run_status";
    assert!(failed(&report, event_case).contains("no control event listed held_calls"));
    assert_none_failed_but(&report, &[name, event_case]);
}

const HELD_STATUS_EVENT_CASE: &str = "held_calls_status_event_matches_run_status";

async fn held_calls_event_defect(defects: Defects, expected: &str) {
    let report = run(&held_call_subject(defects)).await;
    let reason = failed(&report, HELD_STATUS_EVENT_CASE);
    println!("{HELD_STATUS_EVENT_CASE}: {reason}");
    assert!(reason.contains(expected), "{reason}");
    for name in cases_of(&["held_calls_"]) {
        if name != HELD_STATUS_EVENT_CASE {
            assert_eq!(
                report.outcome(name),
                Some(&CaseOutcome::Passed),
                "{name}\n{}",
                report.render()
            );
        }
    }
    assert_none_failed_but(&report, &[HELD_STATUS_EVENT_CASE]);
}

#[tokio::test]
async fn held_calls_missing_event_list_fails_only_status_event_case() {
    held_calls_event_defect(
        Defects {
            held_calls_event_missing: true,
            ..Defects::default()
        },
        "no control event listed held_calls",
    )
    .await;
}

#[tokio::test]
async fn held_calls_wrong_event_key_fails_only_status_event_case() {
    held_calls_event_defect(
        Defects {
            held_calls_event_wrong_key: true,
            ..Defects::default()
        },
        "held_calls differs from run.status",
    )
    .await;
}

#[tokio::test]
async fn held_calls_event_relisted_after_clear_fails_only_status_event_case() {
    held_calls_event_defect(
        Defects {
            held_calls_event_stale: true,
            ..Defects::default()
        },
        "lists the held call after applying its late result",
    )
    .await;
}

#[tokio::test]
async fn held_calls_empty_event_list_fails_only_status_event_case() {
    held_calls_event_defect(
        Defects {
            held_calls_event_empty: true,
            ..Defects::default()
        },
        "held_calls: [] instead of omitting it",
    )
    .await;
}

#[tokio::test]
async fn held_calls_status_event_also_passes_with_typed_live_events() {
    let mut subject = held_call_subject(Defects::default());
    subject.capabilities.insert(Capability::LiveEvents);
    let report = run(&subject).await;
    for name in cases_of(&["held_calls_"]) {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn held_calls_status_event_missing_requirements_are_skipped_by_name() {
    for missing in [
        Capability::RunStatus,
        Capability::Queue,
        Capability::TranscriptReads,
        Capability::RunOps,
        Capability::Streaming,
    ] {
        let mut subject = held_call_subject(Defects::default());
        subject.capabilities.remove(&missing);
        let report = run(&subject).await;
        // A capability the adapter doesn't declare skips the case the same
        // way it skips the other held_calls cases, so a runner's verdict
        // doesn't change.
        assert!(
            matches!(report.outcome(HELD_STATUS_EVENT_CASE),
            Some(CaseOutcome::Skipped { missing: skipped }) if skipped.contains(&missing)),
            "{missing:?}\n{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn held_calls_stale_entry_fails_only_late_result_case() {
    let report = run(&held_call_subject(Defects {
        held_calls_stale: true,
        ..Defects::default()
    }))
    .await;
    let name = "held_calls_applies_late_result";
    let reason = failed(&report, name);
    println!("{name}: {reason}");
    assert!(reason.contains("kept the held call"), "{reason}");
    assert_none_failed_but(&report, &[name]);
}

#[tokio::test]
async fn held_calls_undeclared_group_is_inapplicable_by_name() {
    let mut subject = held_call_subject(Defects::default());
    subject.held_calls_group = false;
    let report = run(&subject).await;
    for name in cases_of(&["held_calls_"]) {
        assert!(matches!(report.outcome(name),
            Some(CaseOutcome::Inapplicable { reason }) if reason == "the runner does not declare held_calls"));
    }
}

use cortexkit_role_llm_runner::points;
use cortexkit_role_llm_runner::send::{delivered_as, Delivered};
use cortexkit_role_llm_runner_conformance::{
    harness::KillMechanism, progress, run_suite, run_suite_with, Capability, CaseOutcome, CaseSpec,
    SetupError, SuiteOptions, SuiteProgress, SuiteReport, SuiteVerdict, CASES, NO_MODEL_HOLD,
};
use fake::{CallStepDefect, Defects, DirectiveDefect, FakeSubject, LineageDefect, RetentionDefect};
use std::{
    collections::BTreeSet,
    ops::Deref,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

struct FakeReport {
    suite: SuiteReport,
    declared: BTreeSet<Capability>,
    call_outcomes_declared: bool,
}

impl FakeReport {
    fn new(subject: &FakeSubject, suite: SuiteReport) -> Self {
        let declared = subject
            .capabilities
            .iter()
            .copied()
            .filter(|capability| !matches!(capability, Capability::KillAt(_)))
            .chain(subject.kill_points.iter().copied().map(Capability::KillAt))
            .collect();
        Self {
            suite,
            declared,
            call_outcomes_declared: subject.call_outcomes_group,
        }
    }
}

impl Deref for FakeReport {
    type Target = SuiteReport;

    fn deref(&self) -> &SuiteReport {
        &self.suite
    }
}

async fn run(subject: &FakeSubject) -> FakeReport {
    let dir = tempfile::tempdir().unwrap();
    FakeReport::new(subject, run_suite(subject, dir.path()).await.unwrap())
}

/// Run `case` alone. The verdict of such a run is always a failure, so look at the outcome.
async fn run_only(subject: &FakeSubject, case: &'static str) -> SuiteReport {
    let dir = tempfile::tempdir().unwrap();
    let options = SuiteOptions::new().only(move |name| name == case);
    let report = run_suite_with(subject, dir.path(), options).await.unwrap();
    let ran: Vec<&str> = report.cases.iter().map(|case| case.case).collect();
    assert_eq!(ran, [case]);
    report
}

#[tokio::test]
async fn tool_routes_call_step_reports_wrong_metadata() {
    let name = "tool_routes_call_step";
    let no_fixture = run_only(&FakeSubject::new(Defects::default()), name).await;
    assert!(
        matches!(no_fixture.outcome(name), Some(CaseOutcome::Inapplicable { reason })
        if reason.contains("tool_routes_fixture"))
    );

    let run_routed = |call_step| async move {
        let mut subject = FakeSubject::new(Defects {
            call_step,
            ..Defects::default()
        });
        subject.capabilities.insert(Capability::ToolRoutesFixture);
        run_only(&subject, name).await
    };
    let faithful = run_routed(None).await;
    assert_eq!(
        faithful.outcome(name),
        Some(&CaseOutcome::Passed),
        "{}",
        faithful.render()
    );

    for (defect, expected) in [
        (CallStepDefect::WrongIndex, "expected index 2, got 3"),
        (
            CallStepDefect::CrossProviderEarlier,
            "expected earlier [0], got [0, 1]",
        ),
        (
            CallStepDefect::DoneOutsideEarlier,
            "done must be a subset of earlier",
        ),
    ] {
        let report = run_routed(Some(defect)).await;
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Failed { reason })
            if reason.contains(expected)),
            "{defect:?}: {}",
            report.render()
        );
        assert!(report.render().contains(&format!("FAIL {name}")));
    }
}

const SEND_PROMOTE_CASES: &[&str] = &[
    "send_promote_active_next_step",
    "send_promote_turn_ended_first",
    "send_promote_run_ends_before_step",
    "send_promote_parked",
    "send_promote_sender_namespace",
    "send_promote_steer_admission",
    "send_promote_request_replay",
    "send_promote_requires_steer",
];

#[tokio::test]
async fn send_promote_faithful_full_suite_executes_every_supported_case() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    for name in SEND_PROMOTE_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
    assert_eq!(
        report.outcome("send_promote_unsupported"),
        Some(&CaseOutcome::Inapplicable {
            reason: "send_promote and steer are declared".into(),
        })
    );
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn send_promote_full_suite_defects_fail_exactly_their_own_case() {
    for (fault, name, expected) in [
        (
            "no_delivery",
            "send_promote_active_next_step",
            "step receipt",
        ),
        (
            "ended_first",
            "send_promote_turn_ended_first",
            "expected Delivered",
        ),
        (
            "drop_at_end",
            "send_promote_run_ends_before_step",
            "turn receipt",
        ),
        ("parked", "send_promote_parked", "expected NotPromoted"),
        (
            "foreign",
            "send_promote_sender_namespace",
            "expected NotQueued",
        ),
        (
            "unknown",
            "send_promote_sender_namespace",
            "expected NotQueued",
        ),
        ("admission", "send_promote_steer_admission", "not refused"),
        (
            "replay",
            "send_promote_request_replay",
            "expected NotPromoted",
        ),
        ("reuse", "send_promote_request_replay", "not refused"),
        (
            "volatile",
            "send_promote_request_replay",
            "expected NotPromoted",
        ),
    ] {
        let report = run(&FakeSubject::new(Defects {
            promote: Some(fault),
            ..Defects::default()
        }))
        .await;
        let reason = failed(&report, name);
        assert!(reason.contains(expected), "{name}: {reason}");
        assert_none_failed_but(&report, &[name]);
        for other in SEND_PROMOTE_CASES {
            if *other != name {
                assert_eq!(
                    report.outcome(other),
                    Some(&CaseOutcome::Passed),
                    "{other}\n{}",
                    report.render()
                );
            }
        }
        println!("{fault}: {name}: {reason}; no other case failed");
    }
}

#[tokio::test]
async fn send_promote_full_suite_unsupported_is_exercised_without_group_or_steer() {
    for steer in [true, false] {
        for fault in [None, Some("unsupported")] {
            let mut subject = FakeSubject::new(Defects {
                promote: fault,
                ..Defects::default()
            });
            subject.capabilities.remove(&Capability::SendPromote);
            if !steer {
                subject.capabilities.remove(&Capability::Steer);
            }
            let report = run(&subject).await;
            if fault.is_some() {
                let reason = failed(&report, "send_promote_unsupported");
                assert!(reason.contains("not refused"), "{reason}");
                assert_none_failed_but(&report, &["send_promote_unsupported"]);
            } else {
                assert_eq!(
                    report.outcome("send_promote_unsupported"),
                    Some(&CaseOutcome::Passed)
                );
                assert_none_failed_but(&report, &[]);
            }
        }
    }
}

#[tokio::test]
async fn run_awaits_faithful_surfaces() {
    let report = run(&head_error_subject(Defects::default())).await;
    for name in cases_of(&["run_awaits_"]) {
        assert_passed(&report, name);
    }
}

const PENDING_RUN_CASES: [&str; 2] = [
    "run_awaits_completed_absent",
    "head_last_run_error_matches_run_status",
];

async fn pending_run_report(send_status: bool, pending_polls: usize) -> (SuiteReport, [usize; 2]) {
    let mut subject = head_error_subject(Defects {
        send_run_id_pending_polls: Some(pending_polls),
        ..Defects::default()
    });
    if send_status {
        subject.capabilities.insert(Capability::SendStatus);
    }
    let current = Arc::clone(&subject.current_case);
    let options = SuiteOptions::new().with_progress(move |event| {
        *current.lock().unwrap() = match event {
            SuiteProgress::CaseStarted { case, .. } => Some(*case),
            _ => None,
        };
    });
    let dir = tempfile::tempdir().unwrap();
    let report = run_suite_with(&subject, dir.path(), options).await.unwrap();
    let calls = subject.route_calls.lock().unwrap();
    let polls = PENDING_RUN_CASES.map(|name| {
        calls
            .iter()
            .filter(|(case, method)| {
                *case == Some(name) && method == cortexkit_role_llm_runner::ops::SESSION_SEND_STATUS
            })
            .count()
    });
    (report, polls)
}

#[tokio::test]
async fn run_awaits_and_last_run_error_follow_pending_sends() {
    let (report, polls) = pending_run_report(true, 1).await;
    for name in PENDING_RUN_CASES {
        assert_feature_passed(&report, name);
    }
    assert_eq!(polls, [2, 4]);
}

#[tokio::test]
async fn run_awaits_and_last_run_error_do_not_poll_undeclared_send_status() {
    let (report, polls) = pending_run_report(false, 0).await;
    for name in PENDING_RUN_CASES {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Failed { reason })
            if reason == "session.send omitted run_id and the runner does not declare send_status")
        );
    }
    assert_eq!(polls, [0, 0]);
}

#[tokio::test]
async fn run_awaits_and_last_run_error_bound_pending_send_polls() {
    let (report, polls) = pending_run_report(true, usize::MAX).await;
    for name in PENDING_RUN_CASES {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Failed { reason })
            if reason.contains("no run found for send") && reason.ends_with("within 400 polls"))
        );
    }
    assert_eq!(polls, [400, 400]);
}

#[tokio::test]
async fn run_awaits_rejects_incorrect_runners() {
    for (name, text, defects) in [
        (
            "run_awaits_surfaces_decode",
            "attempt must be at least 1",
            Defects {
                awaits_malformed: true,
                ..Defects::default()
            },
        ),
        (
            "run_awaits_same_run_agrees",
            "head and run.status disagree",
            Defects {
                awaits_head_disagrees: true,
                ..Defects::default()
            },
        ),
        (
            "run_awaits_error_mapping",
            "terminal error awaits disagrees with shared mapping",
            Defects {
                awaits_wrong_ending: true,
                ..Defects::default()
            },
        ),
        (
            "run_awaits_completed_absent",
            "completed run carries awaits",
            Defects {
                awaits_on_completed: true,
                ..Defects::default()
            },
        ),
        (
            "run_awaits_runner_deadline",
            "runner-owned wait deadline disagrees",
            Defects {
                awaits_wrong_deadline: true,
                ..Defects::default()
            },
        ),
    ] {
        let report = run(&head_error_subject(defects)).await;
        let reason = failed(&report, name);
        assert!(reason.contains(text), "{name}: {reason}");
    }
}

#[tokio::test]
async fn signed_tool_change_default_hook_is_inapplicable_never_failed() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    for name in [
        "signed_tool_edit_strips",
        "signed_tool_reorder_keeps",
        "signed_tool_deferred_addition_strips",
        "signed_tool_note_keeps",
        "signed_tool_resume_identical",
    ] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason })
                if reason.contains("no prefix-bound signed-tool-change fixture")),
            "{name}: {}",
            report.render()
        );
    }
}

const PLAN_NOTE_CASES: &[&str] = &[
    "plan_notes_requires_session_change",
    "plan_notes_pending_until_reconcile",
    "plan_notes_restore_after_delivery",
    "plan_notes_restore_before_delivery",
    "plan_notes_restore_requires_system_note",
    "plan_notes_not_stored_entries",
    "plan_notes_removed_tool_refused",
    "plan_notes_system_note_not_full_text",
];

fn intake_subject(defect: Option<&'static str>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        history_intake_fixture: true,
        history_intake: defect,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::HistoryIntake);
    subject.capabilities.insert(Capability::HostHistory);
    subject
}

#[tokio::test]
async fn history_intake_reference_and_absent_hooks() {
    let names = [
        "history_intake_growing_prefix",
        "history_intake_send_waits_for_history",
        "history_intake_ended_event",
    ];
    let report = run(&intake_subject(None)).await;
    for name in names {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}: {}",
            report.render()
        );
    }
    let mut no_hook = intake_subject(None);
    no_hook.defects.history_intake_fixture = false;
    let report = run(&no_hook).await;
    for name in names {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn history_intake_faulty_fakes_fail_by_name() {
    for (defect, name) in [
        ("early_marker", "history_intake_growing_prefix"),
        ("version", "history_intake_growing_prefix"),
        ("send_refused", "history_intake_send_waits_for_history"),
        ("run_early", "history_intake_send_waits_for_history"),
    ] {
        let report = run(&intake_subject(Some(defect))).await;
        println!("{defect}: {name}: {}", failed(&report, name));
    }
}

const INTAKE_EVENT: &str = "history_intake_ended_event";

async fn intake_event_report(subject: &FakeSubject) -> SuiteReport {
    let dir = tempfile::tempdir().unwrap();
    run_suite_with(
        subject,
        dir.path(),
        SuiteOptions::new().only(|name| name == INTAKE_EVENT),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn history_intake_ended_event_observes_served_streaming() {
    let mut typed = intake_subject(None);
    typed.capabilities.insert(Capability::LiveEvents);
    assert_feature_passed(&intake_event_report(&typed).await, INTAKE_EVENT);

    let mut legacy = intake_subject(None);
    legacy.defects.history_intake_legacy = true;
    let mut unstreamed = intake_subject(None);
    unstreamed.capabilities.remove(&Capability::Streaming);
    for (subject, why) in [
        (&legacy, "before 0.10.95"),
        (&unstreamed, "session.subscribe"),
    ] {
        let report = intake_event_report(subject).await;
        assert!(
            matches!(report.outcome(INTAKE_EVENT), Some(CaseOutcome::Inapplicable { reason })
            if reason.contains(why)),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn history_intake_ended_event_faults_fail_by_name() {
    for typed in [false, true] {
        for (defect, expected) in [
            ("event_missing", "no history_intake_ended event"),
            ("event_duplicate", "exactly one durable"),
            ("event_no_cursor", "exactly one durable"),
            ("event_early", "did not follow the final imported message"),
            ("event_stale_head", "head still carried history_intake"),
        ] {
            let mut subject = intake_subject(Some(defect));
            if typed {
                subject.capabilities.insert(Capability::LiveEvents);
            }
            let report = intake_event_report(&subject).await;
            let failure = failed(&report, INTAKE_EVENT);
            assert!(failure.contains(expected), "{defect}: {failure}");
        }
    }
}

fn note_subject(defect: Option<&'static str>) -> FakeSubject {
    let mut subject = changing(Defects {
        plan_notes_fixture: true,
        plan_notes: defect,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::PlanNotes);
    subject.capabilities.insert(Capability::HostHistory);
    subject
}

#[tokio::test]
async fn plan_notes_reference_and_optional_hooks() {
    let report = run(&note_subject(None)).await;
    for name in PLAN_NOTE_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}: {}",
            report.render()
        );
    }
    let mut no_hook = note_subject(None);
    no_hook.defects.plan_notes_fixture = false;
    let report = run(&no_hook).await;
    for name in &PLAN_NOTE_CASES[1..] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn plan_notes_faulty_fakes_fail_each_case_by_name() {
    for (defect, expected) in [
        ("early_apply", "plan_notes_pending_until_reconcile"),
        ("stored_entry", "plan_notes_not_stored_entries"),
        ("removed_dispatched", "plan_notes_removed_tool_refused"),
        ("removal_message", "plan_notes_removed_tool_refused"),
        ("full_system_text", "plan_notes_system_note_not_full_text"),
        ("applied_plan_notes", "plan_notes_restore_after_delivery"),
        ("applied_plan_notes", "plan_notes_restore_before_delivery"),
        (
            "applied_plan_notes",
            "plan_notes_restore_requires_system_note",
        ),
    ] {
        let report = run(&note_subject(Some(defect))).await;
        println!("{defect}: {expected}: {}", failed(&report, expected));
    }
    let mut missing_dependency = note_subject(None);
    missing_dependency
        .capabilities
        .remove(&Capability::SessionChange);
    let report = run(&missing_dependency).await;
    assert!(failed(&report, "plan_notes_requires_session_change")
        .contains("plan_notes_without_session_change"));
}

#[tokio::test]
async fn plan_notes_undeclared_policy_fault_is_detected_by_name() {
    for defect in [None, Some("undeclared_policy")] {
        let mut subject = note_subject(defect);
        subject.capabilities.remove(&Capability::PlanNotes);
        let report = run(&subject).await;
        let name = "plan_notes_undeclared_policy_refused";
        if defect.is_none() {
            assert_eq!(
                report.outcome(name),
                Some(&CaseOutcome::Passed),
                "{}",
                report.render()
            );
        } else {
            println!("{}", failed(&report, name));
        }
    }
}

fn media_reference_subject(defect: Option<&'static str>) -> FakeSubject {
    let mut subject = attachment_subject("");
    subject.capabilities.insert(Capability::MediaRefs);
    subject.capabilities.insert(Capability::HostHistory);
    subject.descriptor_fixtures = true;
    subject.defects.media = defect;
    subject
}

#[tokio::test]
async fn media_refs_reference_and_faulty_fakes() {
    let names = [
        "media_refs_media_are_refs",
        "media_refs_large_payloads_inline",
        "media_refs_descriptor_digests",
    ];
    let report = run(&media_reference_subject(None)).await;
    for name in names {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}: {}",
            report.render()
        );
    }
    for (defect, expected) in [
        ("refs_bytes", names[0]),
        ("refs_large_text", names[1]),
        ("refs_digest", names[2]),
    ] {
        let report = run(&media_reference_subject(Some(defect))).await;
        println!("{defect}: {expected}: {}", failed(&report, expected));
    }
    let mut no_hook = media_reference_subject(None);
    no_hook.descriptor_fixtures = false;
    let report = run(&no_hook).await;
    for name in names {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn media_refs_flattened_tool_output_is_unchanged_with_opt_in() {
    let mut subject = media_reference_subject(Some("refs_flattened"));
    subject.media_refs_output_hook = true;
    let report = run(&subject).await;
    for name in [
        "media_refs_media_are_refs",
        "media_refs_large_payloads_inline",
        "media_refs_descriptor_digests",
    ] {
        assert_passed(&report, name);
    }
}

#[tokio::test]
async fn media_refs_flattened_tool_output_without_hook_stays_strict() {
    let report = run(&media_reference_subject(Some("refs_flattened"))).await;
    for name in ["media_refs_media_are_refs", "media_refs_descriptor_digests"] {
        let reason = failed(&report, name);
        assert!(reason.contains("media_refs"), "{reason}");
    }
}

#[tokio::test]
async fn media_refs_faulty_tool_output_changes_text_without_references() {
    let mut subject = media_reference_subject(Some("refs_output_changed"));
    subject.media_refs_output_hook = true;
    let report = run(&subject).await;
    let name = "media_refs_media_are_refs";
    let reason = failed(&report, name);
    assert!(
        reason.contains("tool output omitted media_ref but differs from inline"),
        "{reason}"
    );
    println!("FAIL {name}: {reason}");
}

#[tokio::test]
async fn media_refs_tool_output_hook_keeps_envelope_references_strict() {
    let name = "media_refs_descriptor_digests";
    let mut subject = media_reference_subject(Some("refs_flattened_envelope"));
    subject.media_refs_output_hook = true;
    subject.descriptor_case = Some(name);
    assert_passed(&run(&subject).await, name);
    let mut subject = media_reference_subject(Some("refs_envelope_digest"));
    subject.media_refs_output_hook = true;
    subject.descriptor_case = Some(name);
    let reason = failed(&run(&subject).await.suite, name);
    assert!(
        reason.contains("metadata/digests differ from descriptors"),
        "{reason}"
    );
    println!("FAIL {name}: {reason}");
}

fn tool_media_refs_subject(defect: &'static str) -> FakeSubject {
    let mut subject = media_reference_subject(Some(defect));
    subject.capabilities.insert(Capability::ToolMediaRefs);
    subject.media_refs_output_hook = true;
    subject
}

#[tokio::test]
async fn tool_media_refs_requested_and_faulty_runners() {
    let name = "tool_media_refs_requested";
    let report = run(&tool_media_refs_subject("tool_flattened")).await;
    assert_eq!(
        report.outcome(name),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    for (defect, reason) in [
        ("tool_still_flattened", "kept a marker"),
        ("tool_leaks_default", "leaked into a read without"),
        ("tool_bad_digest", "references differ"),
        ("tool_bytes_with_metadata", "media bytes are forbidden"),
        ("tool_changes_payload", "outside tool output"),
        (
            "tool_changes_text",
            "non-media structure differs from descriptors",
        ),
        ("tool_keeps_marker", "kept a marker"),
    ] {
        let report = run(&tool_media_refs_subject(defect)).await;
        let actual = failed(&report, name);
        assert!(actual.contains(reason), "{defect}: {actual}");
        println!("FAIL {name} ({defect}): {actual}");
    }
}

#[tokio::test]
async fn tool_media_refs_invalid_params_and_faulty_runner() {
    let name = "tool_media_refs_invalid_params";
    let report = run(&tool_media_refs_subject("tool_flattened")).await;
    assert_eq!(
        report.outcome(name),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    let reason = failed(
        &run(&tool_media_refs_subject("tool_invalid_accepted"))
            .await
            .suite,
        name,
    );
    assert!(reason.contains("invalid tool_media"), "{reason}");
    println!("FAIL {name}: {reason}");
}

#[tokio::test]
async fn tool_media_refs_non_declaring_runner_is_never_asked() {
    let mut subject = tool_media_refs_subject("tool_non_declaring");
    subject.capabilities.remove(&Capability::ToolMediaRefs);
    let report = run(&subject).await;
    for name in [
        "tool_media_refs_requested",
        "tool_media_refs_invalid_params",
    ] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason })
            if reason.contains("tool_media_refs")),
            "{}",
            report.render()
        );
    }
    assert_passed(&report, "media_refs_media_are_refs");
}

fn missing_groups_inapplicable(
    spec: &CaseSpec,
    declared: &BTreeSet<Capability>,
    outcome: Option<&CaseOutcome>,
) -> bool {
    let Some(CaseOutcome::Inapplicable { reason }) = outcome else {
        return false;
    };
    let Some(reported) = reason.strip_prefix("missing groups: ") else {
        return false;
    };
    let missing = spec
        .requires
        .iter()
        .copied()
        .filter(|group| !declared.contains(group))
        .map(Capability::name);
    reported.split(", ").eq(missing)
}

#[test]
fn missing_groups_inapplicable_requires_the_exact_missing_groups() {
    let spec = CaseSpec {
        name: "example",
        requires: &[Capability::Plans, Capability::Queue],
        requires_any: &[],
        requires_undeclared_any: &[],
        checks: "",
    };
    let accepts = |declared: BTreeSet<_>, reason: &str| {
        missing_groups_inapplicable(
            &spec,
            &declared,
            Some(&CaseOutcome::Inapplicable {
                reason: reason.into(),
            }),
        )
    };
    assert!(accepts(BTreeSet::new(), "missing groups: plans, queue"));
    assert!(!accepts(BTreeSet::new(), "missing groups: plans"));
    assert!(accepts([Capability::Queue].into(), "missing groups: plans"));
    assert!(!accepts(
        [Capability::Queue].into(),
        "missing groups: plans, queue"
    ));
    assert!(!accepts(
        [Capability::Queue].into(),
        "missing groups: turn_end_word"
    ));
    assert!(!accepts(
        [Capability::Plans, Capability::Queue].into(),
        "missing groups: plans"
    ));
}

fn assert_passed(report: &FakeReport, case: &str) {
    // A group-gated case cannot run on every fake. Check its reported reason
    // against the fixture's declarations, not against a list of case names.
    let spec = CASES.iter().find(|spec| spec.name == case).unwrap();
    if missing_groups_inapplicable(spec, &report.declared, report.outcome(case)) {
        return;
    }
    if case.starts_with("tool_routes_") || case.starts_with("fork_tools_") {
        if let Some(CaseOutcome::Inapplicable { reason }) = report.outcome(case) {
            assert!(
                reason == "runner does not declare tool_routes"
                    || reason == "runner does not declare fork_tools"
                    || reason == "runner declares fork_tools",
                "{case}: {reason}"
            );
            return;
        }
    }
    if case.starts_with("host_start_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "role.describe.extensions does not list harness.host_start")
    {
        return;
    }
    if case.starts_with("restart_survival_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason }) if reason == "adapter declares host_survives_restart: false")
    {
        return;
    }
    if case == "plan_mid_run_apply_restart"
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if matches!(reason.as_str(), "adapter supplies no plan-note fixture"
                | "adapter does not opt into plan mid-run apply restart"
                | "session does not declare mid_run_apply"))
    {
        return;
    }
    if case.starts_with("call_yield_")
        || case.starts_with("notice_yield_")
        || case.starts_with("held_release_")
        || case.starts_with("stop_all_")
    {
        if let Some(CaseOutcome::Inapplicable { reason }) = report.outcome(case) {
            assert!(
                reason == "runner does not declare call_yield"
                    || reason == "runner does not declare notice_yield"
                    || reason == "runner does not declare held_release"
                    || reason == "runner does not declare stop_all"
                    || reason.starts_with("adapter supplies no"),
                "{case}: {reason}"
            );
            return;
        }
    }
    if let Some(CaseOutcome::Inapplicable { reason }) = report.outcome(case) {
        if case.starts_with("run_cancel_withdraw_") {
            let missing_group = match case {
                "run_cancel_withdraw_consent_person_stopped"
                | "run_cancel_withdraw_waiting_background_call" => Some("held_calls"),
                "run_cancel_withdraw_leaves_background_call" => Some("call_yield"),
                "run_cancel_withdraw_stop_all_person_stopped" => Some("stop_all"),
                _ => None,
            };
            assert!(
                reason == "adapter supplies no scripted provider that records tool.withdraw"
                    || (case == "run_cancel_withdraw_retries_without_reason_on_old_provider"
                        && reason == "adapter supplies no scripted provider that refuses arguments.reason")
                    || (case == "run_cancel_withdraw_leaves_background_call"
                        && (reason.starts_with("adapter supplies no")
                            || reason == "observing the person-sender session's opening run needs transcript_reads or run_ops"))
                    || missing_group.is_some_and(|group| reason == &format!("the runner does not declare {group}")),
                "{case}: {reason}"
            );
            return;
        }
    }
    if case.starts_with("spending_key_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason.starts_with("adapter cannot drive and observe "))
    {
        return;
    }
    if case.starts_with("history_intake_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { .. }))
    {
        return;
    }
    if (case.starts_with("plan_notes_")
        || case.starts_with("media_refs_")
        || case.starts_with("tool_media_refs_"))
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { .. }))
    {
        return;
    }
    if case.starts_with("kept_items_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason }) if reason == "kept_items is not declared")
    {
        return;
    }
    if case.starts_with("account_route_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason }) if reason == "account_route is not declared")
    {
        return;
    }
    if case.starts_with("message_marks_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason }) if reason == "message_marks is not declared")
    {
        return;
    }
    if case.starts_with("notice_with_speaks_for_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "message_marks is not declared"
                || reason == "notice_with_speaks_for is not declared")
    {
        return;
    }
    if (case.starts_with("sender_attribution_") || case.starts_with("notices_"))
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason.starts_with("the subject declares every one of"))
    {
        return;
    }
    if (ADMISSION_REFRESH_CASES.contains(&case) || APP_READER_CASES.contains(&case))
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason.starts_with("runner does not declare ") || reason == "adapter supplies no named-principal routes")
    {
        return;
    }
    if RUN_READ_CASES
        .iter()
        .chain(SEALED_FORMAT_CASES)
        .any(|name| *name == case)
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason.starts_with("runner does not declare ")
                || reason == "adapter supplies no named-principal routes"
                || reason.starts_with("adapter prepares no "))
    {
        return;
    }
    if case == "read_below_host_marker"
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { .. }))
    {
        return;
    }
    let submit_variant_reason = match case {
        "structured_output_streamed_siblings" => Some("submit_streamed_siblings is not declared; the strict rule is checked by structured_output_sibling_never_dispatched"),
        "structured_output_sibling_never_dispatched" => Some("submit_streamed_siblings is declared; the streamed rule is checked by structured_output_streamed_siblings"),
        _ => None,
    };
    if matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason }) if Some(reason.as_str()) == submit_variant_reason)
    {
        return;
    }
    if (case.starts_with("head_last_run_error_") || case.starts_with("run_awaits_"))
        && matches!(report.outcome(case), Some(CaseOutcome::Skipped { missing }) if missing.contains(&Capability::RunStatus))
    {
        return;
    }
    if case.starts_with("head_last_run_error_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason }) if reason == "runner does not report head.last_run_error" || reason == "adapter cannot script a terminal model failure")
    {
        return;
    }
    if NEW_RETENTION_CASES.contains(&case)
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason }) if reason == "session_retention is not declared")
    {
        return;
    }
    if case.starts_with("system_text_default_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason }) if reason == "runner does not declare system_text_default")
    {
        return;
    }
    if case.starts_with("call_identity_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason }) if reason == "runner does not declare call_identity")
    {
        return;
    }
    if !report.call_outcomes_declared
        && case.starts_with("call_outcomes_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason }) if reason == "runner does not declare call_outcomes")
    {
        return;
    }
    if case.starts_with("rich_ui_stamp_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason }) if reason == "runner does not declare rich_ui_stamp")
    {
        return;
    }
    if case == "head_sender_is_callers_effective_grant"
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason }) if reason == "adapter supplies no two-identity head.sender fixture")
    {
        return;
    }
    if case == "head_model_reflects_recorded_switch"
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason }) if reason == "runner does not report head.model")
    {
        return;
    }
    if case.starts_with("output_refs_")
        && matches!(report.outcome(case),Some(CaseOutcome::Inapplicable { reason }) if reason == "the runner does not declare output_refs" || reason == "the runner declares output_refs")
    {
        return;
    }
    if case.starts_with("held_calls_")
        && matches!(report.outcome(case),
        Some(CaseOutcome::Inapplicable { reason }) if reason == "the runner does not declare held_calls")
    {
        return;
    }
    if matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
    if match case {
        "step_liveness_shape" => reason == "step_liveness is not declared",
        "cut_call_not_run" | "three_cut_steps_end_run" =>
            reason == "adapter cannot stream raw tool argument prefixes",
        "runner_enforced_cap" => matches!(reason.as_str(),
            "max_output_tokens is not declared" | "finish_reason is not declared"
            | "adapter has no scripted provider path without an output cap"),
        _ => false,
    }) {
        return;
    }
    if case == HELD_STATUS_EVENT_CASE
        && (matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason.starts_with("the runner does not declare "))
            || matches!(report.outcome(case), Some(CaseOutcome::Skipped { missing }) if !missing.is_empty()))
    {
        return;
    }
    if case == COST_CASE
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("cannot seed"))
    {
        return;
    }
    if case.starts_with("media_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("byte-backed image"))
    {
        return;
    }
    // A case skipped only for optional groups the subject leaves undeclared.
    if let Some(CaseOutcome::Skipped { missing }) = report.outcome(case) {
        if case == "session_retention_legacy_required"
            && missing
                .iter()
                .all(|group| OPTIONAL_GROUPS.contains(group) || *group == Capability::Retention)
        {
            return;
        }
        if case == "session_retention_pending_durable"
            && missing.iter().all(|group| {
                OPTIONAL_GROUPS.contains(group)
                    || *group == Capability::KillAt(points::RELEASE_PENDING)
            })
        {
            return;
        }
        if !missing.is_empty() && missing.iter().all(|group| OPTIONAL_GROUPS.contains(group)) {
            return;
        }
    }
    if case == "live_attach_replays_step_controls" {
        if let Some(CaseOutcome::Skipped { missing }) = report.outcome(case) {
            let needs = [
                Capability::LiveEvents,
                Capability::Streaming,
                Capability::Queue,
                Capability::TranscriptReads,
                Capability::HoldToolCalls,
            ];
            if !missing.is_empty() && missing.iter().all(|capability| needs.contains(capability)) {
                return;
            }
        }
    }
    if case == NO_RUN_OPS_STEER_CASE {
        if matches!(
            report.outcome(case),
            Some(CaseOutcome::Inapplicable { reason }) if reason.contains("run_ops")
        ) {
            return;
        }
        if let Some(CaseOutcome::Skipped { missing }) = report.outcome(case) {
            let needs = [
                Capability::Steer,
                Capability::Queue,
                Capability::TranscriptReads,
                Capability::HoldToolCalls,
            ];
            if !missing.is_empty() && missing.iter().all(|capability| needs.contains(capability)) {
                return;
            }
        }
    }
    if case == UNDECLARED_MODE_CASE {
        if matches!(
            report.outcome(case),
            Some(CaseOutcome::Inapplicable { reason }) if reason.contains("steer")
        ) {
            return;
        }
        if let Some(CaseOutcome::Skipped { missing }) = report.outcome(case) {
            let needs = [
                Capability::DeliveryOrder,
                Capability::Queue,
                Capability::TranscriptReads,
                Capability::HoldToolCalls,
            ];
            if !missing.is_empty() && missing.iter().all(|capability| needs.contains(capability)) {
                return;
            }
        }
    }
    if case == "delivery_order_template_renders_as_system"
        && matches!(
            report.outcome(case),
            Some(CaseOutcome::Inapplicable { reason })
                if reason.contains("neither steer nor a supported turn_system mode")
        )
    {
        return;
    }
    // The fake leaves interrupt undeclared unless a test declares it, so the
    // cases that interrupt a running turn cannot be asked.
    if INTERRUPT_CASES.contains(&case)
        && matches!(
            report.outcome(case),
            Some(CaseOutcome::Inapplicable { reason }) if reason.contains("interrupt")
        )
    {
        return;
    }
    // A fake narrowing its list modes may leave idle_start out, which the
    // sender case lists.
    if case == SENDER_CASE
        && matches!(
            report.outcome(case),
            Some(CaseOutcome::Inapplicable { reason }) if reason.contains("idle_start")
        )
    {
        return;
    }
    // Legacy fake configurations intentionally do not declare retention.
    // Assert the named skip, never count it as a passed retention case.
    if spec.requires.contains(&Capability::Retention)
        && report.outcome(case)
            == Some(&CaseOutcome::Skipped {
                missing: vec![Capability::Retention],
            })
    {
        return;
    }
    if case.starts_with("archive_pruning_")
        && report.outcome(case)
            == Some(&CaseOutcome::Inapplicable {
                reason: "archive_prunes_reasoning is not declared".into(),
            })
    {
        return;
    }
    if (case.starts_with("run_cancel_by_interrupt_")
        && report.outcome(case)
            == Some(&CaseOutcome::Inapplicable {
                reason: "run_cancel_by_interrupt is not declared".into(),
            }))
        || (case.starts_with("retract_own_send_")
            && report.outcome(case)
                == Some(&CaseOutcome::Inapplicable {
                    reason: "retract_own_send is not declared".into(),
                }))
        || (case == "refresh_relaunch_preserves_runs_and_history"
            && report.outcome(case)
                == Some(&CaseOutcome::Inapplicable {
                    reason: "refresh_relaunch is not declared".into(),
                }))
    {
        return;
    }
    if case.starts_with("tool_upfront_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "runner does not declare tool_upfront")
    {
        return;
    }
    if (case == "plan_facts_admitted" || case.starts_with("system_text_facts_"))
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "runner does not declare plan_facts")
    {
        return;
    }
    // Older fixtures have no confirmed clearing route. Keep their explicit
    // skip separate from the opt-in fixture's required passing coverage.
    if case.starts_with("cleared_ride_") {
        match report.outcome(case) {
            Some(CaseOutcome::Inapplicable { reason })
                if reason == "adapter declares no confirmed clearing route" =>
            {
                return
            }
            _ => {}
        }
    }
    // Legacy fixtures do not opt into these groups or supply their optional
    // metadata/clock hooks. Inapplicable cases are not counted as passing coverage.
    if matches!(
        case,
        "host_parts_agree_with_display_rows" | "model_fallback_agrees_with_display_rows"
    ) && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "host agreement needs both display history and read display facts"
                || reason == "neither form serves host parts"
                || reason == "neither form serves model_fallback")
    {
        return;
    }
    if (case.starts_with("cache_policy_")
        || case.starts_with("keep_warm_")
        || case.starts_with("sender_succession_")
        || case.starts_with("history_intake_")
        || case.starts_with("plan_notes_")
        || case.starts_with("media_refs_")
        || case.starts_with("tool_media_refs_")
        || case.starts_with("adopt_open_")
        || case.starts_with("live_ids_")
        || case.starts_with("message_senders_")
        || case.starts_with("read_display_facts_")
        || case.starts_with("notice_keep_")
        || case.starts_with("tag_read_")
        || case == "delivery_deadline_retry_keeps_original_expiry")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { .. }))
    {
        return;
    }
    if case.starts_with("finish_reason_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "finish_reason is not declared")
    {
        return;
    }
    if case.starts_with("head_selection_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "head_selection is not declared")
    {
        return;
    }
    if (FIRST_SEND_PLAN_REPLY_CASES.contains(&case)
        || FIRST_SEND_PLAN_TRANSCRIPT_CASES.contains(&case))
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason }) if reason == "head_selection is not declared")
    {
        return;
    }
    if case.starts_with("mid_run_model_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "runner does not declare mid_run_model")
    {
        return;
    }
    if case.starts_with("selected_turn_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "runner does not declare selected_turn"
                || (reason.starts_with("missing groups:") && reason.contains("selected_turn")))
    {
        return;
    }
    if BLOCK_ORDER_CASES.contains(&case)
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "block_order is not declared")
    {
        return;
    }
    if case.starts_with("subscribe_lanes_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "subscribe_lanes is not declared")
    {
        return;
    }
    if let Some(CaseOutcome::Inapplicable { reason }) = report.outcome(case) {
        if matches!(
            (case, reason.as_str()),
            (STOPPED_STEP_EVENT_CASE, "step_events is not declared")
                | (STOPPED_RUN_USAGE_CASE, "run_usage is not declared")
                | (
                    STOPPED_STEP_EVENT_CASE | STOPPED_RUN_USAGE_CASE,
                    "queue is not declared"
                        | "run_ops is not declared"
                        | "run_cancel is not declared"
                        | "the adapter cannot hold a model answer mid-stream"
                )
        ) {
            return;
        }
    }
    if SERVICE_TIER_CASES.contains(&case)
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "role.describe does not declare service_tier"
                || reason == "configure_service_tier cannot script this tier fixture")
    {
        return;
    }
    if case.starts_with("signed_tool_")
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "adapter supplies no prefix-bound signed-tool-change fixture")
    {
        return;
    }
    // A supported runner cannot exercise an unsupported operation. Separate
    // no-group and no-steer fixtures must pass this check rather than skip it.
    if case == "send_promote_unsupported"
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "send_promote and steer are declared")
    {
        return;
    }
    if case == "send_promote_requires_steer"
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "send_promote not declared")
    {
        return;
    }
    if (case == DECLARED_MODES_CASE
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "role.describe does not advertise delivery_order_modes"))
        || (case == "delivery_order_list_refused_without_group"
            && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
                if reason == "the subject declares every one of delivery_order, so none is left to refuse"))
    {
        return;
    }
    assert_eq!(
        report.outcome(case),
        Some(&CaseOutcome::Passed),
        "{case}\n{}",
        report.render()
    );
}

fn failed(report: &SuiteReport, case: &str) -> String {
    match report.outcome(case) {
        Some(CaseOutcome::Failed { reason }) => reason.clone(),
        other => panic!("{case} should fail, got {other:?}\n{}", report.render()),
    }
}

/// Optional groups the fake leaves undeclared unless a test declares them.
const OPTIONAL_GROUPS: &[Capability] = &[
    Capability::SendPromote,
    Capability::SendIds,
    Capability::CachePolicy,
    Capability::ForkAnswer,
    Capability::ForkEffort,
    Capability::HistoryIntake,
    Capability::FollowsFolder,
    Capability::BillingOwner,
    Capability::PlanNotes,
    Capability::MediaRefs,
    Capability::ToolMediaRefs,
    Capability::MessageMarks,
    Capability::Plans,
    Capability::SessionRetention,
    Capability::Attachments,
    Capability::RetentionClock,
    Capability::UserCommands,
    Capability::InputTokenCap,
    Capability::MaxSteps,
    Capability::MaxOutputTokens,
    Capability::Temperature,
    Capability::NoTools,
    Capability::TurnDirectives,
    Capability::InterruptReason,
    Capability::StructuredOutput,
    Capability::Adopt,
    Capability::AdoptOpen,
    Capability::AdoptImport,
    Capability::RunToolCalls,
    Capability::RunUsage,
    Capability::SessionUsage,
    Capability::DeliveryOrder,
    Capability::Retract,
    Capability::SendStatus,
    Capability::CallInputReceipt,
    Capability::SessionChange,
    Capability::HostHistory,
    Capability::HistoryDisplay,
    Capability::LiveEvents,
    Capability::ClientMessageId,
    Capability::RunCause,
    Capability::StepEvents,
    Capability::RoutedAccounts,
    Capability::Serves,
    // A harness declaration, not a group: the default fake discards
    // oversized results, and `cutting` fixtures declare it.
    Capability::ToolResultCut,
    // Likewise: only `host_limited` fixtures cut failed results to a host's
    // own limit.
    Capability::ToolResultHostLimit,
    // Likewise: only the `spend_declined` fixture switches these cases on.
    Capability::SpendDeclined,
];

// The in-process fake does not declare session_retention or exercise a real
// process kill at ReleasePending. A separate subprocess fixture covers those
// cases. Head-error cases also need run_status, which some fixtures omit.
// Routed-account, serves and call-input receipt cases use separate opt-in fixtures.
// All other cases must pass.
fn assert_only_session_retention_skipped(report: &SuiteReport) {
    assert!(
        matches!(&report.verdict,
            SuiteVerdict::ConformingForDeclaredCapabilities { declared, skipped }
            if skipped == &if declared.contains(&Capability::RunStatus) {
                vec![Capability::SessionRetention, Capability::CallInputReceipt, Capability::RoutedAccounts, Capability::Serves, Capability::ForkAnswer, Capability::ForkEffort, Capability::ToolResultCut, Capability::ToolResultHostLimit, Capability::SpendDeclined, Capability::KillAt(points::RELEASE_PENDING)]
            } else {
                vec![Capability::RunStatus, Capability::SessionRetention, Capability::CallInputReceipt, Capability::RoutedAccounts, Capability::Serves, Capability::ForkAnswer, Capability::ForkEffort, Capability::ToolResultCut, Capability::ToolResultHostLimit, Capability::SpendDeclined, Capability::KillAt(points::RELEASE_PENDING)]
            }
        ),
        "{}",
        report.render()
    );
}

/// The opt-in cost case: a subject without the seeding hook cannot run it.
const COST_CASE: &str = "per_step_cost_scales_with_new_messages";
const STOPPED_STEP_EVENT_CASE: &str = "step_events_stopped_step_estimated";
const STOPPED_RUN_USAGE_CASE: &str = "run_usage_stopped_step_consistent";

const NEW_RETENTION_CASES: &[&str] = &[
    "session_retention_floor_describe",
    "session_retention_floor",
    "session_retention_release_hold",
    "session_retention_release_after_idle",
    "session_retention_zero_floor_drain",
    "session_retention_release_expect_current",
    "session_retention_release_expect_revision_changed",
    "session_retention_release_expect_run_active",
    "session_retention_release_expect_repeat",
    "session_retention_release_expect_undeclared",
];

/// The cases that interrupt a running turn: inapplicable on a runner
/// without `interrupt`.
const INTERRUPT_CASES: &[&str] = &[
    "run_cause_interrupt_names_the_new_send",
    "delivery_order_ungranted_interrupt_refused",
    "delivery_order_granted_interrupt_interrupts",
];

/// The case reading the `sender` of a plan sender's display row.
const SENDER_CASE: &str = "display_row_names_the_sender_never_in_read";

/// Every case not in `failing` passed.
fn assert_others_passed(report: &FakeReport, failing: &[&str]) {
    for spec in CASES {
        if !failing.contains(&spec.name) {
            assert_passed(report, spec.name);
        }
    }
}

/// The halves of the `send_id` cases that check only what `session.send`
/// answers.
const REPLY_HALVES: &[&str] = &[
    "send_id_retry_same_answer",
    "send_id_retry_settled_same_answer",
    "send_id_reuse_refused_naming_field",
    "delivery_change_refused",
];

/// The cases that retry a send and check the replies: the unsettled one and
/// the one that waits for the run to end first.
const RETRY_REPLY_CASES: &[&str] = &[
    "send_id_retry_same_answer",
    "send_id_retry_settled_same_answer",
];

/// The halves of the `send_id` cases that read what the send wrote.
const WRITTEN_ONCE_HALVES: &[&str] = &[
    "send_id_retry_written_once",
    "send_id_reuse_writes_nothing",
    "delivery_change_writes_nothing",
];

const CHANGED_PLAN_MODEL: &str = "send_id_reuse_first_send_changed_plan_model";
const FIRST_SEND_PLAN_REPLY_CASES: &[&str] = &[
    "send_id_retry_first_send_sparse_plan",
    "send_id_retry_first_send_sparse_plan_settled",
    "send_id_retry_first_send_explicit_plan_model",
    "send_id_retry_first_send_explicit_plan_model_settled",
    CHANGED_PLAN_MODEL,
];
const FIRST_SEND_PLAN_TRANSCRIPT_CASES: &[&str] = &[
    "send_id_retry_first_send_sparse_plan_written_once",
    "send_id_retry_first_send_explicit_plan_model_written_once",
];

fn first_send_plan_cases() -> impl Iterator<Item = &'static str> {
    FIRST_SEND_PLAN_REPLY_CASES
        .iter()
        .chain(FIRST_SEND_PLAN_TRANSCRIPT_CASES)
        .copied()
}

#[tokio::test]
async fn a_faithful_runner_passes_every_case_but_its_simulated_kills_fail_the_run() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    assert_eq!(report.cases.len(), CASES.len());
    for spec in CASES {
        assert_passed(&report, spec.name);
    }
    assert_eq!(report.kills.len(), 6, "{}", report.render());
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

const TIMED_RETENTION_CASES: &[&str] = &[
    "retention_equal_noop",
    "retention_honoured",
    "retention_run_status_expired",
    "retention_no_content_served",
    "retention_active_run_never_expires",
    "crash_at_RetentionTombstoned",
];

fn faithful_runner_with_all_supported_groups() -> FakeSubject {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.insert(Capability::CachePolicy);
    subject.capabilities.insert(Capability::Plans);
    subject.held_calls_group = true;
    subject.capabilities.insert(Capability::RunStatus);
    subject.claim_process_kill = true;
    subject.descriptor_fixtures = true;
    subject.capabilities.insert(Capability::Attachments);
    subject.capabilities.insert(Capability::MediaOnlySend);
    subject.enable_retention();
    subject.capabilities.insert(Capability::InputTokenCap);
    subject.capabilities.insert(Capability::StructuredOutput);
    subject.capabilities.insert(Capability::Adopt);
    subject.capabilities.insert(Capability::RunToolCalls);
    subject.capabilities.insert(Capability::RunUsage);
    subject.capabilities.insert(Capability::SessionUsage);
    subject.capabilities.insert(Capability::DeliveryOrder);
    subject.capabilities.insert(Capability::SendStatus);
    subject.capabilities.insert(Capability::UserCommands);
    subject.capabilities.insert(Capability::HostHistory);
    subject.capabilities.extend([
        Capability::HistoryDisplay,
        Capability::LiveEvents,
        Capability::ClientMessageId,
        Capability::RunCause,
        Capability::StepEvents,
    ]);
    subject.host_prefix_hook = true;
    subject.capabilities.extend([
        Capability::MaxSteps,
        Capability::MaxOutputTokens,
        Capability::Temperature,
        Capability::NoTools,
        Capability::TurnDirectives,
        Capability::InterruptReason,
        Capability::SessionChange,
        // Keeps a cache warm only while tool calls run, so the tool_waits
        // cache cases run here like every other cache_policy case.
        Capability::CacheToolWaits,
    ]);
    // Display rows and live tool events carry call identity, which every
    // other display and live case must still accept.
    subject.call_identity_group = true;
    // Runs carry their plan's rich UI stamp, which every other case must
    // still accept on the rows, events and heads it reads.
    subject.rich_ui_stamp_group = true;
    subject
}

#[tokio::test(start_paused = true)]
async fn a_faithful_runner_whose_kills_end_a_process_passes() {
    let subject = faithful_runner_with_all_supported_groups();
    let started = Instant::now();
    let report = run(&subject).await;
    assert_only_session_retention_skipped(&report);
    assert_passed(&report, "structured_output_sibling_never_dispatched");
    assert!(matches!(
        report.outcome("structured_output_streamed_siblings"),
        Some(CaseOutcome::Inapplicable { reason })
            if reason.contains("submit_streamed_siblings is not declared")
                && reason.contains("structured_output_sibling_never_dispatched")
    ));
    for spec in CASES.iter().filter(|case| {
        case.name.starts_with("media_descriptors_")
            || case.name.starts_with("cache_policy_")
            || case.name == "media_only_send"
            || case.name.starts_with("attachments_")
            || case.name.starts_with("call_identity_")
            || case.name.starts_with("rich_ui_stamp_")
    }) {
        assert_eq!(
            report.outcome(spec.name),
            Some(&CaseOutcome::Passed),
            "{}\n{}",
            spec.name,
            report.render()
        );
    }
    for name in TIMED_RETENTION_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
    eprintln!(
        "{} time-based retention cases passed in {:?}",
        TIMED_RETENTION_CASES.len(),
        started.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn structured_output_streamed_siblings_preserves_faithful_runner_verdict() {
    let mut subject = faithful_runner_with_all_supported_groups();
    subject.submit_streamed_siblings_group = true;
    subject.structured_output_per_session_group = true;
    let report = run(&subject).await;
    assert_only_session_retention_skipped(&report);
    assert_passed(&report, "structured_output_streamed_siblings");
    assert_passed(&report, "structured_output_not_inherited");
    assert!(matches!(
        report.outcome("structured_output_sibling_never_dispatched"),
        Some(CaseOutcome::Inapplicable { reason })
            if reason.contains("submit_streamed_siblings is declared")
                && reason.contains("structured_output_streamed_siblings")
    ));
}

#[tokio::test(start_paused = true)]
async fn without_a_retention_clock_long_cases_skip_by_name_instead_of_waiting() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.enable_retention();
    subject.claim_process_kill = true;
    subject.capabilities.remove(&Capability::RetentionClock);
    subject.retention_delete_ms = 30_000;

    let report = tokio::time::timeout(Duration::from_secs(1), run(&subject))
        .await
        .expect("a missing clock must not make long retention cases wait");
    for name in TIMED_RETENTION_CASES {
        match report.outcome(name) {
            Some(CaseOutcome::SkippedWithReason { missing, reason }) => {
                assert_eq!(missing, &[Capability::RetentionClock], "{name}: {reason}");
                assert!(
                    reason.contains("needs advance_retention_clock"),
                    "{name}: {reason}"
                );
                assert!(reason.contains("real wait would be"), "{name}: {reason}");
                eprintln!("{name}: {reason}");
                assert!(report.render().contains(&format!("SKIP {name}")));
            }
            outcome => panic!(
                "{name} should be skipped with its wait bound, got {outcome:?}\n{}",
                report.render()
            ),
        }
    }
    assert_passed(&report, "retention_zero_refused");
}

#[tokio::test]
async fn a_tail_that_answers_the_oldest_page_fails_the_tail_case() {
    let report = run(&FakeSubject::new(Defects {
        tail_returns_oldest: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "tail_read_is_newest_page");
    assert!(reason.contains("last_ordinal"), "{reason}");
    assert_passed(&report, "range_read_stops_by_count");
}

#[tokio::test]
async fn a_call_key_reused_for_a_recurring_model_id_fails_the_recurring_case() {
    let report = run(&FakeSubject::new(Defects {
        call_key_from_model_id: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "recurring_model_id_distinct_call_keys");
    assert!(reason.contains("share call_key"), "{reason}");
    assert_passed(&report, "sibling_calls_distinct_call_keys");
}

#[tokio::test]
async fn a_crash_cut_sealed_cancelled_fails_the_dispatch_intent_and_interrupted_cases() {
    let report = run(&FakeSubject::new(Defects {
        cancel_cut_runs: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "crash_at_DispatchIntent");
    assert!(reason.contains("cancelled"), "{reason}");
    let reason = failed(&report, "run_result_interrupted_not_cancelled");
    assert!(reason.contains("cancelled"), "{reason}");
    assert_passed(&report, "crash_at_Terminal");
}

#[tokio::test]
async fn step_recorded_resume_passes() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    assert_passed(&report, "crash_at_StepRecorded");
}

#[tokio::test]
async fn recoverable_crash_sealed_instead_of_resumed_fails_by_name() {
    for point in [
        points::SEND_RECORDED,
        points::STEP_RECORDED,
        points::TOOL_RESULT_RECORDED,
    ] {
        let report = run(&FakeSubject::new(Defects {
            seal_recoverable_crash_at: Some(point),
            ..Defects::default()
        }))
        .await;
        let case = format!("crash_at_{point}");
        let reason = failed(&report, &case);
        assert!(reason.contains("must continue to completion"), "{reason}");
        assert_none_failed_but(&report, &[&case]);
    }
}

#[tokio::test]
async fn dispatch_intent_crash_reason_missing_fails_by_name() {
    let report = run(&declaring(
        Capability::InterruptReason,
        Defects {
            crash_reason_missing: true,
            ..Defects::default()
        },
    ))
    .await;
    let cases = [
        "crash_at_DispatchIntent",
        "run_result_interrupted_not_cancelled",
    ];
    for name in cases {
        let reason = failed(&report, name);
        assert!(reason.contains("not runner_crash"), "{reason}");
    }
    assert_none_failed_but(&report, &cases);
}

#[tokio::test]
async fn step_recorded_dispatch_twice_fails() {
    let report = run(&FakeSubject::new(Defects {
        dispatch_twice_on_resume: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "crash_at_StepRecorded");
    assert!(reason.contains("requires exactly one dispatch"), "{reason}");
    assert!(reason.contains("ran 2 times"), "{reason}");
    assert_passed(&report, "crash_at_DispatchIntent");
}

#[tokio::test]
async fn a_group_claimed_on_the_wire_but_skipped_by_the_suite_fails_the_groups_case() {
    for group in ["interrupt", "persistent_reasoning"] {
        let report = run(&FakeSubject::new(Defects {
            claim_unserved_group: Some(group),
            ..Defects::default()
        }))
        .await;
        let reason = failed(&report, "role_describe_groups_complete");
        assert!(
            reason.contains(&format!("declares {group}, which the subject does not")),
            "{reason}"
        );
    }
}

#[tokio::test]
async fn a_subject_declaring_nothing_is_skipped_or_inapplicable_and_never_passes() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.clear();
    subject.kill_points.clear();
    let report = run(&subject).await;
    for spec in CASES {
        if spec.name.starts_with("restart_survival_") {
            assert!(
                matches!(report.outcome(spec.name), Some(CaseOutcome::Inapplicable { reason })
                if reason == "adapter declares host_survives_restart: false")
            );
        }
        if spec.requires.is_empty() {
            continue;
        }
        if spec.name.starts_with("kept_items_") {
            assert_eq!(
                report.outcome(spec.name),
                Some(&CaseOutcome::Inapplicable {
                    reason: "kept_items is not declared".into(),
                })
            );
            continue;
        }
        if spec.name.starts_with("account_route_") {
            assert_eq!(
                report.outcome(spec.name),
                Some(&CaseOutcome::Inapplicable {
                    reason: "account_route is not declared".into(),
                })
            );
            continue;
        }
        if spec.name.starts_with("finish_reason_") {
            assert_eq!(
                report.outcome(spec.name),
                Some(&CaseOutcome::Inapplicable {
                    reason: "finish_reason is not declared".into(),
                })
            );
            continue;
        }
        let stopped_step_group = match spec.name {
            STOPPED_STEP_EVENT_CASE => Some("step_events"),
            STOPPED_RUN_USAGE_CASE => Some("run_usage"),
            _ => None,
        };
        if let Some(group) = stopped_step_group {
            assert_eq!(
                report.outcome(spec.name),
                Some(&CaseOutcome::Inapplicable {
                    reason: format!("{group} is not declared")
                })
            );
            continue;
        }
        if matches!(spec.name, "step_liveness_shape" | "runner_enforced_cap") {
            let group = if spec.name == "step_liveness_shape" {
                "step_liveness"
            } else {
                "max_output_tokens"
            };
            assert_eq!(
                report.outcome(spec.name),
                Some(&CaseOutcome::Inapplicable {
                    reason: format!("{group} is not declared"),
                })
            );
            continue;
        }
        if spec.name.starts_with("head_selection_") {
            assert_eq!(
                report.outcome(spec.name),
                Some(&CaseOutcome::Inapplicable {
                    reason: "head_selection is not declared".into(),
                })
            );
            continue;
        }
        if BLOCK_ORDER_CASES.contains(&spec.name) {
            assert_eq!(
                report.outcome(spec.name),
                Some(&CaseOutcome::Inapplicable {
                    reason: "block_order is not declared".into(),
                })
            );
            continue;
        }
        if spec.name.starts_with("message_marks_")
            || spec.name.starts_with("notice_with_speaks_for_")
        {
            assert_eq!(
                report.outcome(spec.name),
                Some(&CaseOutcome::Inapplicable {
                    reason: "message_marks is not declared".into()
                })
            );
            continue;
        }
        if spec.name.starts_with("notice_keep_") && spec.name != "notice_keep_undeclared" {
            assert_eq!(
                report.outcome(spec.name),
                Some(&CaseOutcome::Inapplicable {
                    reason: "notice_keep is not declared".into()
                })
            );
            continue;
        }
        if spec.name.starts_with("tag_read_") && spec.name != "tag_read_undeclared" {
            assert_eq!(
                report.outcome(spec.name),
                Some(&CaseOutcome::Inapplicable {
                    reason: "tag_read is not declared".into()
                })
            );
            continue;
        }
        if spec.name.starts_with("archive_pruning_") {
            assert_eq!(
                report.outcome(spec.name),
                Some(&CaseOutcome::Inapplicable {
                    reason: "archive_prunes_reasoning is not declared".into()
                })
            );
            continue;
        }
        if spec.name.starts_with("subscribe_lanes_") {
            assert_eq!(
                report.outcome(spec.name),
                Some(&CaseOutcome::Inapplicable {
                    reason: "subscribe_lanes is not declared".into()
                })
            );
            continue;
        }
        if NEW_RETENTION_CASES.contains(&spec.name) {
            assert_eq!(
                report.outcome(spec.name),
                Some(&CaseOutcome::Inapplicable {
                    reason: "session_retention is not declared".into(),
                })
            );
            continue;
        }
        if spec.name == "media_only_send"
            || spec.name.starts_with("cache_policy_")
            || spec.name.starts_with("session_class_")
            || spec.name.starts_with("plan_view_")
            || spec.name.starts_with("keep_warm_")
            || spec.name.starts_with("media_refs_")
            || spec.name.starts_with("tool_media_refs_")
            || spec.name.starts_with("plan_notes_")
            || spec.name.starts_with("adopt_open_")
            || spec.name.starts_with("adopt_import_")
            || spec.name.starts_with("sender_attribution_")
            || spec.name.starts_with("notices_")
            || spec.name.starts_with("cleared_ride_")
            || spec.name.starts_with("sender_succession_")
            || spec.name.starts_with("live_ids_")
            || spec.name.starts_with("message_senders_")
            || spec.name.starts_with("read_display_facts_")
            || spec.name.starts_with("tool_routes_")
            || spec.name.starts_with("fork_tools_")
            || spec.name == "notice_keep_undeclared"
            || spec.name == "tag_read_undeclared"
            || spec.name == "delivery_order_datetime_samples"
            || spec.name == "delivery_deadline_retry_keeps_original_expiry"
        {
            assert_eq!(
                report.outcome(spec.name),
                Some(&CaseOutcome::Inapplicable {
                    reason: format!(
                        "missing groups: {}",
                        spec.requires
                            .iter()
                            .map(|capability| capability.name())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                })
            );
            continue;
        }
        if missing_groups_inapplicable(spec, &report.declared, report.outcome(spec.name)) {
            continue;
        }
        assert!(
            matches!(report.outcome(spec.name), Some(CaseOutcome::Skipped { missing }) if !missing.is_empty()),
            "{}: {:?}",
            spec.name,
            report.outcome(spec.name)
        );
    }
    assert!(report.kills.is_empty());
    match &report.verdict {
        SuiteVerdict::Failed { reasons } => {
            assert_eq!(reasons.len(), 1, "{reasons:?}");
            assert!(reasons[0].contains("no kill was made"), "{reasons:?}");
        }
        other => panic!("a run that declares nothing must not pass, got {other:?}"),
    }
}

#[tokio::test]
async fn undeclared_capabilities_make_the_run_conforming_only_for_the_declared_ones() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.claim_process_kill = true;
    subject.capabilities.remove(&Capability::Streaming);
    subject.capabilities.remove(&Capability::HoldToolCalls);
    let report = run(&subject).await;
    for case in [
        "subscribe_from_head_no_gap_no_duplicate",
        "subscribe_resume_refusals",
        "indeterminate_until_closed",
    ] {
        assert!(
            matches!(report.outcome(case), Some(CaseOutcome::Skipped { .. })),
            "{case}: {:?}",
            report.outcome(case)
        );
    }
    match &report.verdict {
        SuiteVerdict::ConformingForDeclaredCapabilities { declared, skipped } => {
            assert_eq!(
                skipped,
                &vec![
                    Capability::Attachments,
                    Capability::HostHistory,
                    Capability::RunStatus,
                    Capability::Streaming,
                    Capability::Plans,
                    Capability::SessionChange,
                    Capability::Retention,
                    Capability::SessionRetention,
                    Capability::InputTokenCap,
                    Capability::MaxSteps,
                    Capability::MaxOutputTokens,
                    Capability::Temperature,
                    Capability::NoTools,
                    Capability::TurnDirectives,
                    Capability::InterruptReason,
                    Capability::StructuredOutput,
                    Capability::Adopt,
                    Capability::RunToolCalls,
                    Capability::RunUsage,
                    Capability::SessionUsage,
                    Capability::SendStatus,
                    Capability::CallInputReceipt,
                    Capability::UserCommands,
                    Capability::HistoryDisplay,
                    Capability::LiveEvents,
                    Capability::ClientMessageId,
                    Capability::RunCause,
                    Capability::StepEvents,
                    Capability::RoutedAccounts,
                    Capability::Serves,
                    Capability::ForkAnswer,
                    Capability::ForkEffort,
                    Capability::RetentionClock,
                    Capability::HoldToolCalls,
                    Capability::ToolResultCut,
                    Capability::ToolResultHostLimit,
                    Capability::SpendDeclined,
                    Capability::KillAt(points::RELEASE_PENDING)
                ]
            );
            assert!(declared.contains(&Capability::TranscriptReads));
            assert!(!declared.contains(&Capability::Streaming));
        }
        other => panic!("expected conforming for declared capabilities, got {other:?}"),
    }
}

#[tokio::test]
async fn a_runner_declaring_every_delivery_mode_cannot_be_asked_for_an_undeclared_one() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.insert(Capability::Interrupt);
    let report = run(&subject).await;
    assert!(
        matches!(
            report.outcome("undeclared_delivery_refused"),
            Some(CaseOutcome::Inapplicable { .. })
        ),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn a_guaranteed_runner_answering_pending_fails() {
    let report = run(&FakeSubject::new(Defects {
        guaranteed_steer_pending: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "guaranteed_steer_never_pending_or_unknown");
    assert!(reason.contains("pending"), "{reason}");
    assert_passed(&report, "resend_steer_delivered_stable");
}

/// Run the suite against a fake with one held-turn steer defect, prove that
/// the defect produced exactly one invalid answer, and require that it fails the
/// guaranteed-steer check and nothing else.
async fn held_steer_break(defects: Defects, because: &str) {
    let subject = FakeSubject::new(defects);
    let report = run(&subject).await;
    assert_eq!(
        subject.held_steer_break_answers(),
        1,
        "the held-turn break did not apply exactly once\n{}",
        report.render()
    );
    let case = "guaranteed_steer_never_pending_or_unknown";
    let reason = failed(&report, case);
    assert!(reason.contains(because), "{reason}");
    assert_others_passed(&report, &[case]);
    eprintln!("held-turn break applied once; only {case} failed: {reason}");
}

#[tokio::test]
async fn a_guaranteed_runner_answering_pending_into_a_held_turn_fails_only_the_guaranteed_case() {
    held_steer_break(
        Defects {
            held_steer_pending: true,
            ..Defects::default()
        },
        "pending on session.send steer",
    )
    .await;
}

#[tokio::test]
async fn a_guaranteed_runner_answering_pending_on_a_held_turn_resend_fails_only_the_guaranteed_case(
) {
    held_steer_break(
        Defects {
            held_steer_retry_pending: true,
            ..Defects::default()
        },
        "pending on session.send steer re-send",
    )
    .await;
}

#[tokio::test]
async fn a_changed_held_turn_resend_receipt_fails_only_the_guaranteed_case() {
    held_steer_break(
        Defects {
            held_steer_retry_unstable: true,
            ..Defects::default()
        },
        "re-send delivered changed",
    )
    .await;
}

#[tokio::test]
async fn a_steer_answered_after_the_held_turn_ends_fails_only_the_guaranteed_case() {
    held_steer_break(
        Defects {
            held_steer_ends_run: true,
            ..Defects::default()
        },
        "without the held run",
    )
    .await;
}

#[tokio::test]
async fn an_absent_final_held_turn_receipt_fails_only_the_guaranteed_case() {
    held_steer_break(
        Defects {
            held_steer_final_absent: true,
            ..Defects::default()
        },
        "omitted delivered on final re-send after the run ended",
    )
    .await;
}

#[tokio::test]
async fn a_held_turn_receipt_changed_after_release_fails_only_the_guaranteed_case() {
    held_steer_break(
        Defects {
            held_steer_after_release_unstable: true,
            ..Defects::default()
        },
        "final re-send delivered changed",
    )
    .await;
}

#[tokio::test]
async fn a_guaranteed_runner_with_an_absent_first_steer_receipt_passes() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.omit_first_steer_receipt = true;
    let report = run(&subject).await;
    assert_others_passed(&report, &[]);
}

#[tokio::test]
async fn a_guaranteed_runner_defers_held_turn_receipts_until_release() {
    let subject = FakeSubject::new(Defects::default());
    let report = run(&subject).await;
    assert_others_passed(&report, &[]);
    let receipts = subject.held_steer_receipts();
    assert_eq!(receipts.len(), 3);
    assert_eq!(&receipts[..2], &[None, None]);
    assert!(receipts[2].as_ref().unwrap().is_delivered());
}

#[tokio::test]
async fn a_guaranteed_runner_preserves_optional_early_turn_receipts() {
    for receipt in [
        Delivered::new(delivered_as::TURN),
        Delivered::new(delivered_as::TURN).with_ref("run-1"),
    ] {
        let mut subject = FakeSubject::new(Defects::default());
        subject.early_held_steer_receipt = Some(receipt.clone());
        let report = run(&subject).await;
        assert_others_passed(&report, &[]);
        assert_eq!(subject.held_steer_receipts(), vec![Some(receipt); 3]);
    }
}

#[tokio::test]
async fn a_confirm_runner_reports_the_guaranteed_case_as_inapplicable() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.steer_receipt_confirm = true;
    // With no way to hold a turn either, the case must still be inapplicable
    // because the runner declares confirmation receipts, never passed by a
    // steer into an idle session.
    subject.capabilities.remove(&Capability::HoldToolCalls);
    let report = run(&subject).await;
    assert!(matches!(
        report.outcome("guaranteed_steer_never_pending_or_unknown"),
        Some(CaseOutcome::Inapplicable { reason }) if reason.contains("steer_receipt: confirm")
    ));
}

#[tokio::test]
async fn without_held_calls_the_guaranteed_case_is_inapplicable_never_an_idle_pass() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.remove(&Capability::HoldToolCalls);
    let report = run(&subject).await;
    assert!(matches!(
        report.outcome("guaranteed_steer_never_pending_or_unknown"),
        Some(CaseOutcome::Inapplicable { reason }) if reason.contains("hold_tool_calls")
    ));
}

#[tokio::test]
async fn an_unstable_resend_steer_receipt_fails() {
    let report = run(&FakeSubject::new(Defects {
        resend_steer_unstable: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "resend_steer_delivered_stable");
    assert!(reason.contains("re-send delivered changed"), "{reason}");
    assert_passed(&report, "guaranteed_steer_never_pending_or_unknown");
}

#[tokio::test]
async fn a_runner_without_steer_reports_steer_checks_as_inapplicable() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.remove(&Capability::Steer);
    subject.capabilities.remove(&Capability::SendPromote);
    let report = run(&subject).await;
    for case in [
        "guaranteed_steer_never_pending_or_unknown",
        "resend_steer_delivered_stable",
    ] {
        assert!(
            matches!(
                report.outcome(case),
                Some(CaseOutcome::Inapplicable { reason }) if reason.contains("does not declare steer")
            ),
            "{case}: {:?}",
            report.outcome(case)
        );
    }
}

#[tokio::test]
async fn without_transcript_reads_the_reply_halves_run_and_the_written_once_halves_are_inapplicable(
) {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.remove(&Capability::TranscriptReads);
    let report = run(&subject).await;
    for case in REPLY_HALVES {
        assert_passed(&report, case);
    }
    for case in WRITTEN_ONCE_HALVES {
        assert!(
            matches!(
                report.outcome(case),
                Some(CaseOutcome::Inapplicable { reason }) if reason.contains("transcript_reads")
            ),
            "{case}: {:?}\n{}",
            report.outcome(case),
            report.render()
        );
    }
    // The fake refuses session.read and session.head here, as a runner that
    // does not declare transcript_reads would; none should have been asked.
    assert_eq!(subject.transcript_calls(), 0, "{}", report.render());
}

#[tokio::test]
async fn a_retry_naming_another_submission_fails_the_retry_reply_half() {
    let report = run(&FakeSubject::new(Defects {
        retry_new_submission_id: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "send_id_retry_same_answer");
    assert!(reason.contains("submission_id"), "{reason}");
    let reason = failed(&report, "send_id_retry_settled_same_answer");
    assert!(reason.contains("submission_id"), "{reason}");
    assert_others_passed(&report, RETRY_REPLY_CASES);
}

#[tokio::test]
async fn first_send_plan_retry_passes_and_reply_checks_do_not_read_the_transcript() {
    let mut subject = head_selection_subject(None);
    let report = run(&subject).await;
    for name in first_send_plan_cases() {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}: {}",
            report.render()
        );
    }
    for name in FIRST_SEND_PLAN_TRANSCRIPT_CASES {
        assert!(subject.transcript_calls_for(name) > 0, "{name}");
    }

    subject.capabilities.remove(&Capability::TranscriptReads);
    let report = run(&subject).await;
    for name in FIRST_SEND_PLAN_REPLY_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}: {}",
            report.render()
        );
        assert_eq!(subject.transcript_calls_for(name), 0, "{name}");
    }
    for name in FIRST_SEND_PLAN_TRANSCRIPT_CASES {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("transcript_reads")),
            "{name}: {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn first_send_plan_retry_rejects_comparing_the_raw_request_to_the_completed_plan() {
    let mut subject = head_selection_subject(None);
    subject.defects.first_send_plan_retry = Some("compare_completed_plan");
    let report = run(&subject).await;
    let caught: Vec<_> = first_send_plan_cases()
        .filter(|name| *name != CHANGED_PLAN_MODEL)
        .collect();
    for name in &caught {
        let reason = failed(&report, name);
        assert!(
            reason.contains("send_id_reuse") && reason.contains("model"),
            "{name}: {reason}"
        );
    }
    assert_eq!(
        report.outcome(CHANGED_PLAN_MODEL),
        Some(&CaseOutcome::Passed)
    );
    assert_none_failed_but(&report, &caught);
}

#[tokio::test]
async fn first_send_plan_retry_rejects_accepting_a_changed_model_under_the_same_key() {
    let mut subject = head_selection_subject(None);
    subject.defects.first_send_plan_retry = Some("accept_changed_model");
    let report = run(&subject).await;
    let reason = failed(&report, CHANGED_PLAN_MODEL);
    assert!(reason.contains("not refused"), "{reason}");
    assert_none_failed_but(&report, &[CHANGED_PLAN_MODEL]);
}

#[tokio::test]
async fn first_send_plan_retry_reports_missing_fixtures() {
    let report = run(&head_selection_subject(Some("no_fixture"))).await;
    for name in first_send_plan_cases() {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Inapplicable {
                reason: "adapter supplies no selectable model fixture".into()
            }),
            "{name}: {}",
            report.render()
        );
    }

    let mut subject = head_selection_subject(None);
    subject.capabilities.remove(&Capability::ServiceTier);
    subject.defects.first_send_plan_retry = Some("no_second_model");
    let report = run(&subject).await;
    for name in first_send_plan_cases().filter(|name| name.contains("_explicit_")) {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Inapplicable {
                reason: "model fixture supplies no explicit variant or tier".into()
            }),
            "{name}: {}",
            report.render()
        );
    }
    assert_eq!(
        report.outcome(CHANGED_PLAN_MODEL),
        Some(&CaseOutcome::Inapplicable {
            reason: "adapter supplies no second selectable model".into()
        })
    );
    for name in first_send_plan_cases().filter(|name| name.contains("_sparse_")) {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}: {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn a_retry_moving_delivered_back_from_step_to_pending_fails_the_retry_reply_half() {
    let report = run(&FakeSubject::new(Defects {
        retry_delivered_step_then_pending: true,
        ..Defects::default()
    }))
    .await;
    for case in RETRY_REPLY_CASES {
        let reason = failed(&report, case);
        assert!(
            reason.contains("delivered changed from step to pending"),
            "{case}: {reason}"
        );
    }
    assert_others_passed(&report, RETRY_REPLY_CASES);
}

#[tokio::test]
async fn a_retry_changing_unknown_to_step_fails_the_retry_reply_half() {
    let report = run(&FakeSubject::new(Defects {
        retry_delivered_unknown_then_step: true,
        ..Defects::default()
    }))
    .await;
    for case in RETRY_REPLY_CASES {
        let reason = failed(&report, case);
        assert!(
            reason.contains("delivered changed from unknown to step"),
            "{case}: {reason}"
        );
        assert!(reason.contains("unknown is final"), "{case}: {reason}");
    }
    assert_others_passed(&report, RETRY_REPLY_CASES);
}

#[tokio::test]
async fn retries_differing_in_state_after_the_run_ended_fail_only_the_settled_retry_case() {
    let report = run(&FakeSubject::new(Defects {
        retry_state_moves_after_end: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "send_id_retry_settled_same_answer");
    assert!(reason.contains("after its run ended"), "{reason}");
    // The unsettled case cannot tell this from a state still moving, so it
    // passes, as does every other case.
    assert_others_passed(&report, &["send_id_retry_settled_same_answer"]);
}

#[tokio::test]
async fn without_run_ops_the_settled_retry_case_is_skipped_and_nothing_waits() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.claim_process_kill = true;
    subject.capabilities.remove(&Capability::RunOps);
    // Each poll pauses half a second, so a case that waited out the suite's
    // poll bound would take 400 polls, over three minutes. The timeout sits
    // under that, so a case that waits on a run it cannot observe fails this
    // test by name instead of passing slowly or hanging it. It sits well over
    // an honest suite run, which other cases' half-second polls make take
    // about half a minute on a loaded host.
    subject.pause_for = Some(Duration::from_millis(500));
    let report = tokio::time::timeout(Duration::from_secs(150), run(&subject))
        .await
        .expect("the suite did not finish within 150 seconds on a runner without run_ops");
    assert_passed(&report, "send_id_retry_same_answer");
    assert_eq!(
        report.outcome("send_id_retry_settled_same_answer"),
        Some(&CaseOutcome::Skipped {
            missing: vec![Capability::RunOps]
        }),
        "{}",
        report.render()
    );
    // The fake refuses run.result here, as a runner that does not declare
    // run_ops would; none should have been asked.
    assert_eq!(subject.run_result_calls(), 0, "{}", report.render());
    match &report.verdict {
        SuiteVerdict::ConformingForDeclaredCapabilities { skipped, .. } => {
            assert_eq!(
                skipped,
                &vec![
                    Capability::Attachments,
                    Capability::HostHistory,
                    Capability::RunOps,
                    Capability::RunStatus,
                    Capability::Plans,
                    Capability::SessionChange,
                    Capability::Retention,
                    Capability::SessionRetention,
                    Capability::InputTokenCap,
                    Capability::MaxSteps,
                    Capability::MaxOutputTokens,
                    Capability::Temperature,
                    Capability::NoTools,
                    Capability::TurnDirectives,
                    Capability::InterruptReason,
                    Capability::StructuredOutput,
                    Capability::Adopt,
                    Capability::RunToolCalls,
                    Capability::RunUsage,
                    Capability::SessionUsage,
                    Capability::SendStatus,
                    Capability::CallInputReceipt,
                    Capability::UserCommands,
                    Capability::HistoryDisplay,
                    Capability::LiveEvents,
                    Capability::ClientMessageId,
                    Capability::RunCause,
                    Capability::StepEvents,
                    Capability::RoutedAccounts,
                    Capability::Serves,
                    Capability::ForkAnswer,
                    Capability::ForkEffort,
                    Capability::RetentionClock,
                    Capability::ToolResultCut,
                    Capability::ToolResultHostLimit,
                    Capability::SpendDeclined,
                    Capability::KillAt(points::RELEASE_PENDING)
                ],
                "{}",
                report.render()
            );
        }
        other => panic!(
            "expected conforming for declared capabilities, got {other:?}\n{}",
            report.render()
        ),
    }
}

#[tokio::test]
async fn a_reuse_answered_instead_of_refused_fails_the_reuse_reply_halves() {
    let report = run(&FakeSubject::new(Defects {
        reuse_accepted: true,
        ..Defects::default()
    }))
    .await;
    for case in [
        "send_id_reuse_refused_naming_field",
        "delivery_change_refused",
    ] {
        let reason = failed(&report, case);
        assert!(reason.contains("not refused"), "{case}: {reason}");
    }
    // The fake answers the reuse as a retry and writes nothing, so the
    // written-once halves still pass.
    assert_others_passed(
        &report,
        &[
            "send_id_reuse_refused_naming_field",
            "delivery_change_refused",
        ],
    );
}

#[tokio::test]
async fn a_retry_moving_delivered_from_pending_to_unknown_passes() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.queue_receipt_pending_then_unknown = true;
    let report = run(&subject).await;
    assert_others_passed(&report, &[]);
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

/// A faulty fake with the default (partial) declarations: its run has a
/// failing case and cases gated off for a missing capability.
fn tail_returns_oldest() -> FakeSubject {
    FakeSubject::new(Defects {
        tail_returns_oldest: true,
        ..Defects::default()
    })
}

#[tokio::test]
async fn progress_reports_every_case_started_then_finished_in_suite_order() {
    let subject = tail_returns_oldest();
    let events = Arc::new(Mutex::new(Vec::new()));
    let recorder = Arc::clone(&events);
    let options = SuiteOptions::new()
        .with_progress(move |event: &SuiteProgress| recorder.lock().unwrap().push(event.clone()));
    let dir = tempfile::tempdir().unwrap();
    let report = run_suite_with(&subject, dir.path(), options).await.unwrap();
    let events = events.lock().unwrap().clone();

    assert_eq!(events.len(), 2 * CASES.len(), "{events:#?}");
    let mut gated = 0;
    for (index, (spec, pair)) in CASES.iter().zip(events.chunks(2)).enumerate() {
        assert_eq!(
            pair[0],
            SuiteProgress::CaseStarted {
                case: spec.name,
                index,
                total: CASES.len(),
            }
        );
        match &pair[1] {
            SuiteProgress::CaseFinished {
                case,
                outcome,
                elapsed_ms,
            } => {
                assert_eq!(*case, spec.name);
                assert_eq!(Some(outcome), report.outcome(spec.name), "{case}");
                // A case skipped for a missing capability is decided before
                // anything runs, so its START and END come back to back.
                if matches!(outcome, CaseOutcome::Skipped { .. }) {
                    gated += 1;
                    assert!(*elapsed_ms < 1_000, "{case} took {elapsed_ms} ms");
                }
            }
            other => panic!("expected {} to finish, got {other:?}", spec.name),
        }
    }
    assert!(gated > 0, "the run should gate off at least one case");
    assert!(events.iter().any(|event| matches!(
        event,
        SuiteProgress::CaseFinished {
            case: "tail_read_is_newest_page",
            outcome: CaseOutcome::Failed { .. },
            ..
        }
    )));
}

/// The property progress exists for: START goes out before a case does any
/// work, so a case stuck in the runner leaves START with no END. The
/// callback marks the case the suite is in from its START to its END, and
/// the fake labels every route request it receives with that mark.
#[tokio::test]
async fn progress_starts_each_case_before_its_route_calls() {
    let subject = tail_returns_oldest();
    let current = Arc::clone(&subject.current_case);
    let options = SuiteOptions::new().with_progress(move |event: &SuiteProgress| {
        *current.lock().unwrap() = match event {
            SuiteProgress::CaseStarted { case, .. } => Some(*case),
            _ => None,
        };
    });
    let dir = tempfile::tempdir().unwrap();
    let report = run_suite_with(&subject, dir.path(), options).await.unwrap();
    let calls = subject.route_calls.lock().unwrap().clone();

    let outside: Vec<&str> = calls
        .iter()
        .filter(|(case, _)| case.is_none())
        .map(|(_, method)| method.as_str())
        .collect();
    assert!(
        outside.is_empty(),
        "{} of {} route requests arrived outside every case's START..END: {outside:?}",
        outside.len(),
        calls.len()
    );
    let with_calls: std::collections::BTreeSet<&str> =
        calls.iter().filter_map(|(case, _)| *case).collect();
    for case in &with_calls {
        // A case skipped for a missing capability never reaches the runner,
        // so requests labelled with it belong to some other case.
        assert!(
            !matches!(report.outcome(case), Some(CaseOutcome::Skipped { .. })),
            "route requests were labelled with {case}, which was skipped"
        );
    }
    assert!(
        with_calls.contains("tail_read_is_newest_page"),
        "{with_calls:?}"
    );
    assert!(
        with_calls.len() >= 50,
        "only {} cases made route requests",
        with_calls.len()
    );
}

#[tokio::test]
async fn run_suite_reports_the_same_with_or_without_progress() {
    // A fake keeps state between runs (held calls, sessions), so each run
    // gets its own.
    let plain = run(&tail_returns_oldest()).await;
    let dir = tempfile::tempdir().unwrap();
    let no_options = run_suite_with(&tail_returns_oldest(), dir.path(), SuiteOptions::new())
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let events = Arc::new(Mutex::new(0usize));
    let counter = Arc::clone(&events);
    let observed = run_suite_with(
        &tail_returns_oldest(),
        dir.path(),
        SuiteOptions::new().with_progress(move |_: &SuiteProgress| *counter.lock().unwrap() += 1),
    )
    .await
    .unwrap();
    assert!(matches!(plain.verdict, SuiteVerdict::Failed { .. }));
    assert_eq!(plain.suite, no_options);
    assert_eq!(plain.suite, observed);
    assert_eq!(*events.lock().unwrap(), 2 * CASES.len());
}

/// Only the chosen cases reach the runner and the report, with the same outcomes
/// as in a whole run. The verdict never takes that for a conforming runner.
#[tokio::test]
async fn only_the_chosen_cases_run_and_the_verdict_says_so() {
    let whole = run(&tail_returns_oldest()).await;
    let subject = tail_returns_oldest();
    let current = Arc::clone(&subject.current_case);
    let events = Arc::new(Mutex::new(Vec::new()));
    let recorder = Arc::clone(&events);
    let options = SuiteOptions::new()
        .only(|case| case.starts_with("tail_read_"))
        .with_progress(move |event: &SuiteProgress| {
            let started = match event {
                SuiteProgress::CaseStarted { case, index, total } => {
                    recorder.lock().unwrap().push((*case, *index, *total));
                    Some(*case)
                }
                _ => None,
            };
            *current.lock().unwrap() = started;
        });
    let dir = tempfile::tempdir().unwrap();
    let report = run_suite_with(&subject, dir.path(), options).await.unwrap();

    let expected: Vec<&str> = CASES
        .iter()
        .map(|spec| spec.name)
        .filter(|case| case.starts_with("tail_read_"))
        .collect();
    assert!(expected.contains(&"tail_read_is_newest_page"));
    let ran: Vec<&str> = report.cases.iter().map(|case| case.case).collect();
    assert_eq!(ran, expected);
    for case in &expected {
        assert_eq!(report.outcome(case), whole.suite.outcome(case), "{case}");
    }
    let started: Vec<_> = expected
        .iter()
        .enumerate()
        .map(|(index, case)| (*case, index, expected.len()))
        .collect();
    assert_eq!(*events.lock().unwrap(), started);
    for (case, method) in subject.route_calls.lock().unwrap().iter() {
        assert!(
            case.is_some_and(|case| expected.contains(&case)),
            "{method} was asked outside the chosen cases"
        );
    }
    let SuiteVerdict::Failed { reasons } = &report.verdict else {
        panic!("{:?}", report.verdict);
    };
    // The broken case, and that the run was a part. Missing kills are no finding.
    assert_eq!(reasons.len(), 2, "{reasons:?}");
    assert!(reasons[0].starts_with("tail_read_is_newest_page: "));
    let part = format!("only {} of {} cases", expected.len(), CASES.len());
    assert!(reasons[1].starts_with(&part), "{reasons:?}");
}

/// A mistyped name must not look like a success.
#[tokio::test]
async fn a_choice_without_any_case_is_no_pass() {
    let dir = tempfile::tempdir().unwrap();
    let options = SuiteOptions::new().only(|case| case == "tail_raed_is_newest_page");
    let report = run_suite_with(&tail_returns_oldest(), dir.path(), options)
        .await
        .unwrap();
    assert!(report.cases.is_empty());
    assert!(matches!(
        &report.verdict,
        SuiteVerdict::Failed { reasons } if reasons[0].starts_with("only 0 of ")
    ));
}

/// The ready-made stderr printer fits `with_progress` as is. It is not run
/// here: its lines would bypass the test harness's output capture.
#[allow(dead_code)]
fn stderr_lines_fit_suite_options() -> SuiteOptions {
    SuiteOptions::new().with_progress(progress::stderr_lines())
}

// Retention tests use the fake's explicit clock hook and can therefore run with
// Tokio time paused; real subjects may use the same hook or short real waits.
fn with_both_retention_groups() -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        // This fake's parked queue requires an existing session. The policy
        // lifecycle tests use a separate fixture that can park the first send.
        not_delivered: Some("no_fixture"),
        ..Defects::default()
    });
    subject.enable_retention();
    subject.capabilities.insert(Capability::SessionRetention);
    subject
}

#[tokio::test(start_paused = true)]
async fn both_retention_groups_preserve_legacy_retention() {
    let mut subject = with_both_retention_groups();
    subject.capabilities.insert(Capability::RunStatus);
    subject.claim_process_kill = true;
    let report = run(&subject).await;
    assert_cases_passed(
        &report,
        &[
            "retention_honoured",
            "retention_run_status_expired",
            "retention_no_content_served",
            "retention_shorten_continues_history_version",
            "retention_equal_noop",
            "retention_active_run_never_expires",
            "crash_at_RetentionTombstoned",
        ],
    );
}

#[tokio::test(start_paused = true)]
async fn both_retention_groups_preserve_send_params_across_restart() {
    let mut subject = with_both_retention_groups();
    subject
        .capabilities
        .extend([Capability::StructuredOutput, Capability::SendStatus]);
    let report = run(&subject).await;
    assert_cases_passed(
        &report,
        &[
            "crash_at_Admitted",
            "crash_at_SendRecorded",
            "crash_at_StepRecorded",
            "crash_at_DispatchIntent",
            "crash_at_ToolResultRecorded",
            "crash_at_Terminal",
            "structured_output_frozen_across_restart",
            RESEND_CASE,
            STATUS_CASE,
        ],
    );
}

fn assert_cases_passed(report: &FakeReport, names: &[&str]) {
    let failures: Vec<_> = names
        .iter()
        .filter_map(|name| {
            let outcome = report.outcome(name);
            (outcome != Some(&CaseOutcome::Passed)).then(|| format!("{name}: {outcome:?}"))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[tokio::test(start_paused = true)]
async fn retention_no_content_passes_when_title_is_refused() {
    use cortexkit_role_llm_runner::{errors, ops};
    use cortexkit_role_llm_runner_conformance::{
        harness::Harness, LlmRunnerSubject, Reply, RunnerRoute,
    };
    use serde_json::json;

    let mut subject = FakeSubject::new(Defects::default());
    subject.enable_retention();
    let root = tempfile::tempdir().unwrap();
    let handle = subject.spawn(root.path()).await.unwrap();
    let session = "reject-unknown-title";
    let route = subject
        .session_route(&handle, session, &subject.owner_stamp())
        .await
        .unwrap();
    let mut params = serde_json::Value::Object(subject.send_fields(session, true));
    params["prompt"] = json!("first");
    params["send_id"] = json!("first-send");
    params["title"] = json!("not a send member");
    let reply = route.request(ops::SESSION_SEND, params).await.unwrap();
    let Reply::Error(error) = reply else {
        panic!("send with title was not refused: {reply:?}");
    };
    assert_eq!(error.code, errors::INVALID_PARAMS);
    assert_eq!(error.detail, Some(json!({"field":"title"})));

    let mut subject = FakeSubject::new(Defects::default());
    subject.enable_retention();
    let report = run(&subject).await;
    assert_passed(&report, "retention_no_content_served");
}

#[tokio::test]
async fn both_retention_groups_refuse_a_send_with_both_members() {
    use cortexkit_role_llm_runner::{errors, ops};
    use cortexkit_role_llm_runner_conformance::{
        harness::Harness, LlmRunnerSubject, Reply, RunnerRoute,
    };
    use serde_json::json;

    let subject = with_both_retention_groups();
    let root = tempfile::tempdir().unwrap();
    let handle = subject.spawn(root.path()).await.unwrap();
    let session = "both-retention-members";
    let route = subject
        .session_route(&handle, session, &subject.owner_stamp())
        .await
        .unwrap();
    let mut params = serde_json::Value::Object(subject.send_fields(session, true));
    params["prompt"] = json!("first");
    params["send_id"] = json!("first-send");
    params["retention"] = json!(1);
    params["retention_policy"] =
        json!({"keep":"forever","archive_after_days":0,"backup":false,"request_dumps":false});
    let reply = route.request(ops::SESSION_SEND, params).await.unwrap();
    let Reply::Error(error) = reply else {
        panic!("send with both retention members was not refused: {reply:?}");
    };
    assert_eq!(error.code, errors::INVALID_PARAMS);
    assert_eq!(error.detail, Some(json!({"field":"retention_policy"})));
}

async fn retention_break(defect: RetentionDefect, expected: &str, paused: bool) {
    let mut subject = FakeSubject::new(Defects::default());
    subject.enable_retention();
    subject.claim_process_kill = true;
    subject.retention_defect = defect;
    subject.held_paused = paused;
    if defect == RetentionDefect::WithoutGroupIgnored {
        subject.capabilities.remove(&Capability::Retention);
    }
    let report = run(&subject).await;
    let reason = failed(&report, expected);
    let failing: Vec<_> = report
        .cases
        .iter()
        .filter_map(|case| match &case.outcome {
            CaseOutcome::Failed { reason } => Some(format!("{}: {reason}", case.case)),
            _ => None,
        })
        .collect();
    // A retention defect must not trip an unrelated contract check.
    for spec in CASES.iter().filter(|spec| {
        !spec.name.starts_with("retention_") && spec.name != "crash_at_RetentionTombstoned"
    }) {
        assert_passed(&report, spec.name);
    }
    eprintln!(
        "NON-VACUITY BREAK {defect:?}: expected {expected}: {reason}; all failures: {}",
        failing.join("; ")
    );
}

macro_rules! retention_violation {
    ($name:ident, $defect:ident, $case:literal) => {
        #[tokio::test(start_paused = true)]
        async fn $name() {
            retention_break(RetentionDefect::$defect, $case, false).await;
        }
    };
}

retention_violation!(
    retention_violation_ignored_fails_by_name,
    Ignore,
    "retention_honoured"
);
retention_violation!(
    retention_violation_empty_fails_by_name,
    Empty,
    "retention_honoured"
);
retention_violation!(
    retention_violation_timestamp_fails_by_name,
    Timestamp,
    "retention_honoured"
);
retention_violation!(
    retention_violation_lineage_reused_fails_by_name,
    ReuseLineage,
    "retention_honoured"
);
retention_violation!(
    retention_violation_inherited_fails_by_name,
    Inherit,
    "retention_honoured"
);
retention_violation!(
    retention_violation_shorten_ignored_fails_by_name,
    ShortenIgnored,
    "retention_shorten_continues_history_version"
);
retention_violation!(
    retention_violation_shorten_replaces_fails_by_name,
    ShortenReplaces,
    "retention_shorten_continues_history_version"
);
retention_violation!(
    retention_violation_equal_refused_fails_by_name,
    EqualRefused,
    "retention_equal_noop"
);
retention_violation!(
    retention_violation_lengthen_accepted_fails_by_name,
    LengthenAccepted,
    "retention_lengthen_refused"
);
retention_violation!(
    retention_violation_late_opt_in_fails_by_name,
    LateOptInAccepted,
    "retention_late_opt_in_refused"
);
retention_violation!(
    retention_violation_zero_fails_by_name,
    ZeroAccepted,
    "retention_zero_refused"
);
retention_violation!(
    retention_violation_above_max_fails_by_name,
    AboveMaxAccepted,
    "retention_above_max_refused"
);
retention_violation!(
    retention_violation_max_detail_fails_by_name,
    MaxDetailMissing,
    "retention_above_max_refused"
);
retention_violation!(
    retention_violation_without_group_fails_by_name,
    WithoutGroupIgnored,
    "retention_without_group_refused"
);
retention_violation!(
    retention_violation_held_fails_by_name,
    ExpireHeld,
    "retention_active_run_never_expires"
);
retention_violation!(
    retention_violation_clock_fails_by_name,
    ClockNotRestarted,
    "retention_active_run_never_expires"
);

#[tokio::test(start_paused = true)]
async fn retention_violation_paused_fails_by_name() {
    retention_break(
        RetentionDefect::ExpireHeld,
        "retention_active_run_never_expires",
        true,
    )
    .await;
}
retention_violation!(
    retention_violation_never_purges_fails_by_name,
    NeverPurge,
    "retention_honoured"
);
retention_violation!(
    retention_violation_restart_fails_by_name,
    TombstoneForgotten,
    "crash_at_RetentionTombstoned"
);
retention_violation!(
    retention_violation_prompt_fails_by_name,
    PromptLeak,
    "retention_no_content_served"
);
retention_violation!(
    retention_violation_tool_fails_by_name,
    ToolLeak,
    "retention_no_content_served"
);
retention_violation!(
    retention_violation_status_fails_by_name,
    Status,
    "retention_run_status_expired"
);

#[tokio::test(start_paused = true)]
async fn retention_paused_non_terminal_run_passes() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.insert(Capability::Plans);
    subject.held_calls_group = true;
    subject.capabilities.insert(Capability::RunStatus);
    subject.capabilities.insert(Capability::Attachments);
    subject.enable_retention();
    subject.claim_process_kill = true;
    subject.capabilities.insert(Capability::InputTokenCap);
    subject.capabilities.insert(Capability::StructuredOutput);
    subject.capabilities.insert(Capability::Adopt);
    subject.capabilities.insert(Capability::RunToolCalls);
    subject.capabilities.insert(Capability::RunUsage);
    subject.capabilities.insert(Capability::SessionUsage);
    subject.capabilities.insert(Capability::DeliveryOrder);
    subject.capabilities.insert(Capability::SendStatus);
    subject.capabilities.insert(Capability::UserCommands);
    subject.capabilities.insert(Capability::HostHistory);
    subject.capabilities.extend([
        Capability::HistoryDisplay,
        Capability::LiveEvents,
        Capability::ClientMessageId,
        Capability::RunCause,
        Capability::StepEvents,
    ]);
    subject.host_prefix_hook = true;
    subject.capabilities.extend([
        Capability::MaxSteps,
        Capability::MaxOutputTokens,
        Capability::Temperature,
        Capability::NoTools,
        Capability::TurnDirectives,
        Capability::InterruptReason,
        Capability::SessionChange,
    ]);
    subject.held_paused = true;
    let report = run(&subject).await;
    assert_passed(&report, "retention_active_run_never_expires");
    assert_only_session_retention_skipped(&report);
}

#[tokio::test(start_paused = true)]
async fn retention_status_is_inapplicable_when_not_served() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.insert(Capability::Plans);
    subject.capabilities.insert(Capability::Attachments);
    subject.enable_retention();
    subject.claim_process_kill = true;
    subject.capabilities.insert(Capability::InputTokenCap);
    subject.capabilities.insert(Capability::StructuredOutput);
    subject.capabilities.insert(Capability::Adopt);
    subject.capabilities.insert(Capability::RunToolCalls);
    subject.capabilities.insert(Capability::RunUsage);
    subject.capabilities.insert(Capability::SessionUsage);
    subject.capabilities.insert(Capability::DeliveryOrder);
    subject.capabilities.insert(Capability::SendStatus);
    subject.capabilities.insert(Capability::UserCommands);
    subject.capabilities.insert(Capability::HostHistory);
    subject.capabilities.extend([
        Capability::HistoryDisplay,
        Capability::LiveEvents,
        Capability::ClientMessageId,
        Capability::RunCause,
        Capability::StepEvents,
    ]);
    subject.host_prefix_hook = true;
    subject.capabilities.extend([
        Capability::MaxSteps,
        Capability::MaxOutputTokens,
        Capability::Temperature,
        Capability::NoTools,
        Capability::TurnDirectives,
        Capability::InterruptReason,
        Capability::SessionChange,
    ]);
    subject.advertise_status = false;
    let report = run(&subject).await;
    assert!(
        matches!(report.outcome("retention_run_status_expired"), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("run.status"))
    );
    assert_only_session_retention_skipped(&report);
    println!(
        "retention_status_is_inapplicable_when_not_served verdict: {:?}",
        report.verdict
    );
}

#[tokio::test(start_paused = true)]
async fn retention_requires_a_real_tombstone_process_kill() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.enable_retention();
    let report = run(&subject).await;
    let reason = failed(&report, "crash_at_RetentionTombstoned");
    assert!(reason.contains("requires a real process kill"), "{reason}");
    for spec in CASES
        .iter()
        .filter(|s| s.name.starts_with("retention_") && s.name != "retention_without_group_refused")
    {
        assert_passed(&report, spec.name);
    }
}

#[tokio::test]
async fn run_attribution_installed_fixture_passes() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    assert_passed(&report, "run_attribution_per_message");
}

#[tokio::test]
async fn run_attribution_accepts_an_unattributed_system_prefix() {
    let report = run(&FakeSubject::new(Defects {
        system_prefix_row: true,
        ..Defects::default()
    }))
    .await;
    assert_passed(&report, "run_attribution_per_message");
}

#[tokio::test]
async fn run_attribution_missing_fixture_fails_by_name() {
    let report = run(&FakeSubject::new(Defects {
        attribution_fixture_missing: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, "run_attribution_per_message").contains("hook is missing"));
}

#[tokio::test]
async fn run_attribution_impossible_fixture_names_only_unknown_origin_skip() {
    let report = run(&FakeSubject::new(Defects {
        attribution_cannot_hold_unattributable: true,
        ..Defects::default()
    }))
    .await;
    assert!(
        matches!(report.outcome("run_attribution_per_message"), Some(CaseOutcome::PassedWithInapplicableRule { reason }) if reason.contains("unknown-origin") && reason.contains("CannotHoldUnattributable"))
    );
    assert!(report
        .render()
        .contains("PASS run_attribution_per_message (one rule not applicable by declaration:"));
    let broken = run(&FakeSubject::new(Defects {
        attribution_cannot_hold_unattributable: true,
        attribution_wrong_final: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&broken, "run_attribution_per_message").contains("final is not last-only"));
}

#[tokio::test]
async fn run_attribution_missing_run_fails_by_name() {
    let report = run(&FakeSubject::new(Defects {
        attribution_missing_run: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, "run_attribution_per_message").contains("missing run"));
}

#[tokio::test]
async fn run_attribution_wrong_final_fails_by_name() {
    let report = run(&FakeSubject::new(Defects {
        attribution_wrong_final: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, "run_attribution_per_message").contains("final is not last-only"));
}

#[tokio::test]
async fn run_attribution_invented_run_fails_by_name() {
    let report = run(&FakeSubject::new(Defects {
        attribution_invent_run: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, "run_attribution_per_message").contains("invented run attribution"));
}

#[tokio::test]
async fn run_attribution_running_final_fails_by_name() {
    let report = run(&FakeSubject::new(Defects {
        attribution_running_final: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, "run_attribution_per_message").contains("durable terminal=false"));
}

#[tokio::test]
async fn run_attribution_tool_result_final_fails_by_name() {
    let report = run(&FakeSubject::new(Defects {
        attribution_assistant_only_final: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, "run_attribution_per_message").contains("durable terminal=true"));
}

const BOUNDARY_CANCEL_CASES: &[&str] = &[
    "run_cancel_step_boundary_finishes_tool_batch",
    "run_cancel_unlisted_at_refused",
    "run_cancel_step_boundary_escalates_to_now",
];

#[tokio::test]
async fn boundary_cancel_cases_pass_for_a_faithful_runner() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    for name in BOUNDARY_CANCEL_CASES {
        assert_passed(&report, name);
    }
}

#[tokio::test]
async fn boundary_cancel_cases_skip_by_name_when_discovery_omits_the_point() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.cancel_step_boundary = false;
    let report = run(&subject).await;
    for name in BOUNDARY_CANCEL_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::SkippedWithReason {
                missing: vec![Capability::RunCancel],
                reason: "role.describe.run_cancel.at does not list step_boundary".into(),
            }),
            "{name}\n{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn boundary_cancel_case_rejects_a_runner_starting_another_step() {
    let report = run(&FakeSubject::new(Defects {
        cancel_starts_next_step: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "run_cancel_step_boundary_finishes_tool_batch");
    assert!(reason.contains("another model step"), "{reason}");
    assert_others_passed(&report, &["run_cancel_step_boundary_finishes_tool_batch"]);
}

#[tokio::test]
async fn unlisted_cancel_case_rejects_a_runner_ignoring_at() {
    let report = run(&FakeSubject::new(Defects {
        cancel_accepts_unlisted_at: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "run_cancel_unlisted_at_refused");
    assert!(reason.contains("not refused"), "{reason}");
    assert_others_passed(&report, &["run_cancel_unlisted_at_refused"]);
}

#[tokio::test]
async fn escalation_cancel_case_rejects_a_runner_ignoring_now() {
    let report = run(&FakeSubject::new(Defects {
        cancel_ignores_escalation: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "run_cancel_step_boundary_escalates_to_now");
    assert!(reason.contains("did not end"), "{reason}");
    assert_others_passed(&report, &["run_cancel_step_boundary_escalates_to_now"]);
}

const INPUT_CAP_CASES: &[&str] = &[
    "input_token_cap_at_limit",
    "input_token_cap_crossing_tools",
    "input_token_cap_restart_between_episodes",
    "input_token_cap_raise_refused",
    "input_token_cap_closed_members",
    "input_token_cap_usage_unreported",
];

async fn input_cap_case(name: &str) {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.insert(Capability::InputTokenCap);
    subject.capabilities.insert(Capability::StructuredOutput);
    let report = run(&subject).await;
    assert_eq!(
        report.outcome(name),
        Some(&CaseOutcome::Passed),
        "{name}: {:?}",
        report.outcome(name)
    );
}

#[tokio::test]
async fn input_token_cap_at_limit() {
    input_cap_case("input_token_cap_at_limit").await;
}
#[tokio::test]
async fn input_token_cap_crossing_tools() {
    input_cap_case("input_token_cap_crossing_tools").await;
}
#[tokio::test]
async fn input_token_cap_restart_between_episodes() {
    input_cap_case("input_token_cap_restart_between_episodes").await;
}
#[tokio::test]
async fn input_token_cap_raise_refused() {
    input_cap_case("input_token_cap_raise_refused").await;
}
#[tokio::test]
async fn input_token_cap_closed_members() {
    input_cap_case("input_token_cap_closed_members").await;
}
#[tokio::test]
async fn input_token_cap_usage_unreported() {
    input_cap_case("input_token_cap_usage_unreported").await;
}

#[tokio::test]
async fn input_token_cap_undeclared_cases_skip_by_name() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    for name in INPUT_CAP_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Skipped {
                missing: vec![Capability::InputTokenCap]
            }),
            "{name}"
        );
        assert!(report.render().contains(&format!("SKIP {name}")));
    }
}

const STRUCTURED_OUTPUT_CASES: &[&str] = &[
    "structured_output_final_text_enforced_passed",
    "structured_output_final_text_with_tools_refused",
    "structured_output_submit_tool_ends_run",
    "structured_output_reserved_name_refused",
    "structured_output_absent_without_submit",
    "structured_output_failed_validation_completes",
    "structured_output_frozen_across_restart",
    "structured_output_not_inherited",
    "structured_output_external_ref_refused",
    "structured_output_sibling_never_dispatched",
];

#[tokio::test(start_paused = true)]
async fn structured_output_host_unsupported_keeps_other_cases_and_verdict() {
    for variants in [false, true] {
        let mut subject = faithful_runner_with_all_supported_groups();
        subject.defects.structured_output_host_unsupported = true;
        subject.submit_streamed_siblings_group = variants;
        subject.structured_output_per_session_group = variants;
        let report = run(&subject).await;
        assert_only_session_retention_skipped(&report);
        for name in STRUCTURED_OUTPUT_CASES {
            if matches!(
                *name,
                "structured_output_final_text_enforced_passed"
                    | "structured_output_submit_tool_ends_run"
            ) {
                assert!(
                    matches!(
                        report.outcome(name),
                        Some(CaseOutcome::Inapplicable { reason })
                            if reason == "set_structured_output_support(Some(true)) refused: host cannot constrain structured output"
                    ),
                    "{name}: {:?}",
                    report.outcome(name)
                );
            } else if *name == "structured_output_sibling_never_dispatched" && variants {
                assert!(
                    matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason })
                    if reason.contains("submit_streamed_siblings"))
                );
            } else {
                assert_eq!(
                    report.outcome(name),
                    Some(&CaseOutcome::Passed),
                    "{name}: {:?}",
                    report.outcome(name)
                );
            }
        }
        if variants {
            assert_eq!(
                report.outcome("structured_output_streamed_siblings"),
                Some(&CaseOutcome::Passed)
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn structured_output_host_unsupported_passes_every_case_it_runs() {
    let mut subject = faithful_runner_with_all_supported_groups();
    subject.defects.structured_output_host_unsupported = true;
    subject.submit_streamed_siblings_group = true;
    subject.structured_output_per_session_group = true;
    let report = run(&subject).await;
    assert_only_session_retention_skipped(&report);
    let executed: Vec<_> = report
        .cases
        .iter()
        .filter(|case| {
            !matches!(
                case.outcome,
                CaseOutcome::Inapplicable { .. }
                    | CaseOutcome::Skipped { .. }
                    | CaseOutcome::SkippedWithReason { .. }
            )
        })
        .collect();
    assert!(!executed.is_empty());
    for case in executed {
        assert!(
            matches!(
                case.outcome,
                CaseOutcome::Passed | CaseOutcome::PassedWithInapplicableRule { .. }
            ),
            "{}: {:?}",
            case.case,
            case.outcome
        );
    }
}

#[tokio::test]
async fn structured_output_false_host_unsupported_fails_reason_cases_by_name() {
    let mut subject = FakeSubject::new(Defects {
        structured_output_claims_host_unsupported: true,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::StructuredOutput);
    let report = run(&subject).await;
    for name in [
        "structured_output_absent_without_submit",
        "structured_output_failed_validation_completes",
        "structured_output_not_inherited",
        "structured_output_sibling_never_dispatched",
        "structured_output_frozen_across_restart",
    ] {
        let reason = failed(&report, name);
        assert!(reason.contains("host_unsupported"), "{name}: {reason}");
        let expected = if name == "structured_output_failed_validation_completes" {
            "route_unsupported"
        } else {
            "catalog_unknown"
        };
        assert!(reason.contains(expected), "{name}: {reason}");
    }
    assert_passed(&report, "structured_output_final_text_enforced_passed");
    assert_passed(&report, "structured_output_submit_tool_ends_run");
}

#[tokio::test]
async fn structured_output_hidden_host_unsupported_fails_reason_cases_by_name() {
    let mut subject = FakeSubject::new(Defects {
        structured_output_host_unsupported: true,
        structured_output_hides_host_unsupported: true,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::StructuredOutput);
    let report = run(&subject).await;
    for name in [
        "structured_output_absent_without_submit",
        "structured_output_failed_validation_completes",
        "structured_output_not_inherited",
        "structured_output_sibling_never_dispatched",
        "structured_output_frozen_across_restart",
    ] {
        let reason = failed(&report, name);
        assert!(
            reason.contains("expected submit_tool best_effort Some(\"host_unsupported\")"),
            "{name}: {reason}"
        );
    }
}

async fn structured_output_case(name: &str) {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.insert(Capability::StructuredOutput);
    let report = run(&subject).await;
    assert_eq!(
        report.outcome(name),
        Some(&CaseOutcome::Passed),
        "{name}: {:?}",
        report.outcome(name)
    );
}

#[tokio::test]
async fn structured_output_final_text_enforced_passed() {
    structured_output_case("structured_output_final_text_enforced_passed").await;
}
#[tokio::test]
async fn structured_output_final_text_with_tools_refused() {
    structured_output_case("structured_output_final_text_with_tools_refused").await;
}
#[tokio::test]
async fn structured_output_submit_tool_ends_run() {
    structured_output_case("structured_output_submit_tool_ends_run").await;
}
#[tokio::test]
async fn structured_output_reserved_name_refused() {
    structured_output_case("structured_output_reserved_name_refused").await;
}
#[tokio::test]
async fn structured_output_absent_without_submit() {
    structured_output_case("structured_output_absent_without_submit").await;
}
#[tokio::test]
async fn structured_output_failed_validation_completes() {
    structured_output_case("structured_output_failed_validation_completes").await;
}
#[tokio::test]
async fn structured_output_frozen_across_restart() {
    structured_output_case("structured_output_frozen_across_restart").await;
}
#[tokio::test]
async fn structured_output_not_inherited() {
    structured_output_case("structured_output_not_inherited").await;
}
#[tokio::test]
async fn structured_output_per_session_checks_session_admission() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.insert(Capability::StructuredOutput);
    subject.structured_output_per_session_group = true;
    let report = run(&subject).await;
    assert_passed(&report, "structured_output_not_inherited");
}

#[tokio::test]
async fn structured_output_per_session_accepting_omission_fails_by_name() {
    let mut subject = FakeSubject::new(Defects {
        structured_output_session_omission_accepted: true,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::StructuredOutput);
    subject.structured_output_per_session_group = true;
    let report = run(&subject).await;
    let reason = failed(&report, "structured_output_not_inherited");
    assert!(
        reason.contains("session-wide structured_output change"),
        "{reason}"
    );
}
#[tokio::test]
async fn structured_output_external_ref_refused() {
    structured_output_case("structured_output_external_ref_refused").await;
}
#[tokio::test]
async fn structured_output_sibling_never_dispatched() {
    structured_output_case("structured_output_sibling_never_dispatched").await;
}

#[tokio::test]
async fn structured_output_streamed_siblings() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.submit_streamed_siblings_group = true;
    subject
        .capabilities
        .extend([Capability::StructuredOutput, Capability::RunToolCalls]);
    let report = run(&subject).await;
    assert_passed(&report, "structured_output_streamed_siblings");
    assert!(matches!(
        report.outcome("structured_output_sibling_never_dispatched"),
        Some(CaseOutcome::Inapplicable { reason })
            if reason.contains("submit_streamed_siblings")
    ));
}

#[tokio::test]
async fn structured_output_streamed_siblings_buffered_early_call() {
    let mut subject = FakeSubject::new(Defects {
        structured_output_buffers_siblings: true,
        ..Defects::default()
    });
    subject.submit_streamed_siblings_group = true;
    subject
        .capabilities
        .extend([Capability::StructuredOutput, Capability::RunToolCalls]);
    let report = run(&subject).await;
    assert_passed(&report, "structured_output_streamed_siblings");
}

#[tokio::test]
async fn structured_output_streamed_siblings_dispatching_after_submit_fails_by_name() {
    let mut subject = FakeSubject::new(Defects {
        structured_output_dispatches_after_submit: true,
        ..Defects::default()
    });
    subject.submit_streamed_siblings_group = true;
    subject.capabilities.insert(Capability::StructuredOutput);
    let report = run(&subject).await;
    let reason = failed(&report, "structured_output_streamed_siblings");
    assert!(
        reason.contains("emitted after submit_result was invoked 1 times"),
        "{reason}"
    );
}

#[tokio::test]
async fn structured_output_streamed_siblings_undeclared_is_inapplicable() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.insert(Capability::StructuredOutput);
    let report = run(&subject).await;
    assert!(matches!(
        report.outcome("structured_output_streamed_siblings"),
        Some(CaseOutcome::Inapplicable { reason })
            if reason.contains("submit_streamed_siblings")
                && reason.contains("structured_output_sibling_never_dispatched")
    ));
    assert_passed(&report, "structured_output_sibling_never_dispatched");
}

#[tokio::test]
async fn structured_output_undeclared_cases_skip_by_name() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    for name in STRUCTURED_OUTPUT_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Skipped {
                missing: vec![Capability::StructuredOutput]
            }),
            "{name}"
        );
        assert!(report.render().contains(&format!("SKIP {name}")));
    }
}

#[tokio::test]
async fn a_runner_dispatching_a_submit_sibling_fails_only_the_sibling_case() {
    let mut subject = FakeSubject::new(Defects {
        structured_output_dispatches_siblings: true,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::StructuredOutput);
    let report = run(&subject).await;
    let reason = failed(&report, "structured_output_sibling_never_dispatched");
    assert!(reason.contains("was invoked 1 times"), "{reason}");
    for name in STRUCTURED_OUTPUT_CASES {
        if *name != "structured_output_sibling_never_dispatched" {
            assert_passed(&report, name);
        }
    }
}

const ADOPT_CASES: &[&str] = &[
    "adopt_binds_owner_without_a_run",
    "adopt_exact_repeat_replays_reply",
    "adopt_send_id_reuse_names_plan",
    "adopt_plan_drift_refused",
    "adopt_during_active_run",
    "adopt_other_owner_refused",
    "adopt_same_owner_readopts",
    "adopt_then_owner_sends",
];

fn adopting(defects: Defects) -> FakeSubject {
    let mut subject = FakeSubject::new(defects);
    subject.capabilities.insert(Capability::Adopt);
    subject
}

async fn adopt_case(name: &str) {
    let report = run(&adopting(Defects::default())).await;
    assert_eq!(
        report.outcome(name),
        Some(&CaseOutcome::Passed),
        "{name}: {:?}",
        report.outcome(name)
    );
}

#[tokio::test]
async fn adopt_binds_owner_without_a_run() {
    adopt_case("adopt_binds_owner_without_a_run").await;
}
#[tokio::test]
async fn adopt_exact_repeat_replays_reply() {
    adopt_case("adopt_exact_repeat_replays_reply").await;
}
#[tokio::test]
async fn adopt_send_id_reuse_names_plan() {
    adopt_case("adopt_send_id_reuse_names_plan").await;
}
#[tokio::test]
async fn adopt_plan_drift_refused() {
    adopt_case("adopt_plan_drift_refused").await;
}
#[tokio::test]
async fn adopt_during_active_run() {
    adopt_case("adopt_during_active_run").await;
}
#[tokio::test]
async fn adopt_other_owner_refused() {
    adopt_case("adopt_other_owner_refused").await;
}
#[tokio::test]
async fn adopt_same_owner_readopts() {
    adopt_case("adopt_same_owner_readopts").await;
}
#[tokio::test]
async fn adopt_then_owner_sends() {
    adopt_case("adopt_then_owner_sends").await;
}

const ADOPT_WHILE_WAITING: &str = "adopt_while_a_change_waits";

fn adopting_with_changes(defects: Defects) -> FakeSubject {
    let mut subject = adopting(defects);
    subject.capabilities.insert(Capability::SessionChange);
    subject
}

#[tokio::test]
async fn adopt_while_a_change_waits_accepts_both_plans() {
    let report = run_only(
        &adopting_with_changes(Defects::default()),
        ADOPT_WHILE_WAITING,
    )
    .await;
    assert_eq!(
        report.outcome(ADOPT_WHILE_WAITING),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn adopt_while_a_change_waits_rejects_each_fault_by_name() {
    use fake::AdoptPendingFault::*;

    for (fault, reason) in [
        (
            ReplyWithEffective,
            "latest accepted plan answered applied_plan_digest",
        ),
        (RefuseAccepted, "plan_drift"),
        (ApplyOnAdopt, "got applied_generation 1 and pending None"),
        (DropOnAdopt, "got applied_generation 0 and pending None"),
        (
            DriftAgainstEffective,
            "plan_drift must name the latest accepted plan as frozen",
        ),
    ] {
        let subject = adopting_with_changes(Defects {
            adopt_pending: Some(fault),
            ..Defects::default()
        });
        let report = run_only(&subject, ADOPT_WHILE_WAITING).await;
        let message = failed(&report, ADOPT_WHILE_WAITING);
        assert!(message.contains(reason), "{fault:?}: {message}");
        if fault == RefuseAccepted {
            assert!(
                message.contains("session.adopt with the latest accepted plan"),
                "{message}"
            );
        }
    }
}

#[tokio::test]
async fn adopt_while_a_change_waits_skips_without_session_change() {
    let subject = adopting(Defects::default());
    let report = run_only(&subject, ADOPT_WHILE_WAITING).await;
    assert_eq!(
        report.outcome(ADOPT_WHILE_WAITING),
        Some(&CaseOutcome::Skipped {
            missing: vec![Capability::SessionChange]
        }),
        "{}",
        report.render(),
    );
    assert_eq!(subject.adopt_calls(), 0);
}

#[tokio::test]
async fn adopt_while_a_change_waits_is_inapplicable_if_already_applied() {
    let subject = adopting_with_changes(Defects {
        apply_refresh_before_adoption: true,
        ..Defects::default()
    });
    let report = run_only(&subject, ADOPT_WHILE_WAITING).await;
    assert!(
        matches!(report.outcome(ADOPT_WHILE_WAITING), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("already applied")),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn adopt_cases_without_an_outside_turn_are_inapplicable() {
    let report = run(&adopting(Defects {
        no_adopt_host_sessions: true,
        ..Defects::default()
    }))
    .await;
    for name in ADOPT_CASES {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("outside turn")),
            "{name}: {:?}",
            report.outcome(name)
        );
    }
    assert_passed(&report, "adopt_host_turn_is_a_run");
}

#[tokio::test]
async fn without_the_adopt_group_no_adoption_is_sent_and_its_cases_skip_by_name() {
    let subject = FakeSubject::new(Defects::default());
    let report = run(&subject).await;
    for name in ADOPT_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Skipped {
                missing: vec![Capability::Adopt]
            }),
            "{name}"
        );
        assert!(report.render().contains(&format!("SKIP {name}")));
    }
    assert_eq!(subject.adopt_calls(), 0, "{}", report.render());
}

#[tokio::test]
async fn an_adoption_that_writes_a_message_fails_the_adopt_cases() {
    let subject = adopting(Defects {
        adopt_writes_message: true,
        ..Defects::default()
    });
    let report = run(&subject).await;
    for name in [
        "adopt_binds_owner_without_a_run",
        "adopt_exact_repeat_replays_reply",
        "adopt_send_id_reuse_names_plan",
        "adopt_plan_drift_refused",
        "adopt_during_active_run",
        "adopt_other_owner_refused",
        "adopt_same_owner_readopts",
    ] {
        let reason = failed(&report, name);
        assert!(
            reason.contains("changed the transcript"),
            "{name}: {reason}"
        );
    }
}

#[tokio::test]
async fn an_adoption_taking_over_another_owner_fails_only_the_owner_case() {
    let subject = adopting(Defects {
        adopt_takes_over_owner: true,
        ..Defects::default()
    });
    let report = run(&subject).await;
    let reason = failed(&report, "adopt_other_owner_refused");
    assert!(reason.contains("was answered"), "{reason}");
    for name in ADOPT_CASES {
        if *name != "adopt_other_owner_refused" {
            assert_passed(&report, name);
        }
    }
}

/// A subject declaring `capability`, with `defects`.
fn declaring(capability: Capability, defects: Defects) -> FakeSubject {
    let mut subject = FakeSubject::new(defects);
    subject.capabilities.insert(capability);
    subject
}

/// A fake declaring `delivery_order` and `queue`, but not `steer`.
fn delivery_order_without_steer(defects: Defects) -> FakeSubject {
    let mut subject = declaring(Capability::DeliveryOrder, defects);
    subject.capabilities.remove(&Capability::Steer);
    subject.capabilities.remove(&Capability::SendPromote);
    subject
}

/// The cases a capability gates, by name prefix.
fn cases_of(prefixes: &[&str]) -> Vec<&'static str> {
    CASES
        .iter()
        .map(|spec| spec.name)
        .filter(|name| prefixes.iter().any(|prefix| name.starts_with(prefix)))
        .collect()
}

/// Run `capability`'s cases on a fake with `defects`: every case in
/// `failing` fails with a reason containing its text, and every other case
/// of the capability passes.
async fn only_these_fail(
    capability: Capability,
    prefixes: &[&str],
    defects: Defects,
    failing: &[(&str, &str)],
) {
    let report = run(&declaring(capability, defects)).await;
    for (name, text) in failing {
        let reason = failed(&report, name);
        assert!(reason.contains(text), "{name}: {reason}");
    }
    for name in cases_of(prefixes) {
        // A case that needs the capability left undeclared cannot be asked.
        if matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })) {
            continue;
        }
        if !failing.iter().any(|(failing, _)| *failing == name) {
            assert_passed(&report, name);
        }
    }
}

const TOOL_CALL_PREFIXES: &[&str] = &["run_tool_calls_"];
const ORDER_PREFIXES: &[&str] = &["delivery_order_"];
const USAGE_PREFIXES: &[&str] = &["run_usage_"];
const SESSION_USAGE_CASES: &[&str] = &[
    "session_usage_sums_runs_since_first",
    "session_usage_rewind_never_decreases",
    "session_usage_unknown_fields_absent",
    "head_model_reflects_recorded_switch",
];

async fn head_sender_defect(defects: Defects, expected: Option<&str>) {
    let mut subject = declaring(Capability::DeliveryOrder, defects);
    subject.head_sender_fixtures = true;
    let report = run(&subject).await;
    let name = "head_sender_is_callers_effective_grant";
    if let Some(reason) = expected {
        assert!(
            failed(&report, name).contains(reason),
            "{}",
            report.render()
        );
        assert_none_failed_but(&report, &[name]);
    } else {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
        assert_none_failed_but(&report, &[]);
    }
}

#[tokio::test]
async fn head_sender_correct_runner_passes() {
    head_sender_defect(Defects::default(), None).await;
}

#[tokio::test]
async fn head_fallback_wire_defects_fail_the_named_case() {
    let name = "head_fallback_valid_and_declared";
    for (until, declares, reason) in [
        ("idle", true, "idle fallback requires until_ms"),
        ("probe", false, "fallback without declaring head_fallback"),
    ] {
        let report = run(&FakeSubject::new(Defects {
            head_fallback_until: Some(until),
            declare_head_fallback: declares,
            ..Defects::default()
        }))
        .await;
        let failure = failed(&report, name);
        assert!(failure.contains(reason), "{name}: {failure}");
        assert_none_failed_but(&report, &[name]);
    }
}

#[tokio::test]
async fn head_backup_wire_defects_fail_the_named_case() {
    let name = "head_backup_valid_and_declared";
    for (since_ms, declares, reason) in [
        (1_790_000_000_000, true, None),
        (0, true, Some("backup.since_ms must be a time")),
        (
            1_790_000_000_000,
            false,
            Some("backup without declaring head_backup"),
        ),
    ] {
        let report = run(&FakeSubject::new(Defects {
            head_backup_since_ms: Some(since_ms),
            declare_head_backup: declares,
            ..Defects::default()
        }))
        .await;
        let Some(reason) = reason else {
            assert_none_failed_but(&report, &[]);
            continue;
        };
        let failure = failed(&report, name);
        assert!(failure.contains(reason), "{name}: {failure}");
        assert_none_failed_but(&report, &[name]);
    }
}

fn head_sender_outcome(report: &SuiteReport) -> &CaseOutcome {
    report
        .outcome("head_sender_is_callers_effective_grant")
        .expect("the case ran")
}

#[tokio::test]
async fn head_sender_closed_default_reads_without_app_readers_is_inapplicable() {
    let mut subject = declaring(
        Capability::DeliveryOrder,
        Defects {
            closed_default_reads: true,
            ..Defects::default()
        },
    );
    subject.head_sender_fixtures = true;
    let report = run(&subject).await;
    assert!(
        matches!(head_sender_outcome(&report), CaseOutcome::Inapplicable { reason } if reason.contains("without app_readers the case can't request read access")),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn head_sender_closed_default_reads_with_app_readers_passes() {
    let mut subject = declaring(
        Capability::DeliveryOrder,
        Defects {
            closed_default_reads: true,
            declare_app_readers: true,
            ..Defects::default()
        },
    );
    subject.head_sender_fixtures = true;
    let report = run(&subject).await;
    assert_eq!(
        head_sender_outcome(&report),
        &CaseOutcome::Passed,
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn head_sender_listed_reader_refused_fails_by_name() {
    let mut subject = declaring(
        Capability::DeliveryOrder,
        Defects {
            closed_default_reads: true,
            declare_app_readers: true,
            app_readers_reject_listed: true,
            ..Defects::default()
        },
    );
    subject.head_sender_fixtures = true;
    let report = run(&subject).await;
    assert!(
        failed(&report, "head_sender_is_callers_effective_grant")
            .contains("although the plan lists it in readers"),
        "{}",
        report.render()
    );
}

const ADMISSION_REFRESH_CASES: &[&str] = &[
    "refresh_added_sender_admitted_at_acceptance",
    "refresh_removed_sender_refused_at_acceptance",
];
const APP_READER_CASES: &[&str] = &[
    "app_readers_listed_reader_admitted",
    "app_readers_unlisted_reader_refused",
    "app_readers_reader_cannot_send",
    "app_readers_all_reads",
];

fn admission_subject(defects: Defects) -> FakeSubject {
    let mut subject = declaring(Capability::DeliveryOrder, defects);
    subject.capabilities.insert(Capability::SessionChange);
    subject.head_sender_fixtures = true;
    subject
}

#[tokio::test]
async fn refresh_sender_acceptance_correct_runner_passes_idle_and_held_run() {
    let report = run(&admission_subject(Defects::default())).await;
    for name in ADMISSION_REFRESH_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn refresh_sender_acceptance_next_run_only_runner_fails_both_cases_by_name() {
    let report = run(&admission_subject(Defects {
        refreshed_senders_wait_for_next_run: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, ADMISSION_REFRESH_CASES[0]).contains("scope_owner_mismatch"));
    assert!(failed(&report, ADMISSION_REFRESH_CASES[1]).contains("not refused"));
    assert_none_failed_but(&report, ADMISSION_REFRESH_CASES);
}

#[tokio::test]
async fn refresh_sender_acceptance_each_missing_group_is_inapplicable_by_name() {
    for missing in [
        Capability::SessionChange,
        Capability::DeliveryOrder,
        Capability::Queue,
        Capability::TranscriptReads,
    ] {
        let mut subject = admission_subject(Defects::default());
        subject.capabilities.remove(&missing);
        let report = run(&subject).await;
        for name in ADMISSION_REFRESH_CASES {
            assert!(
                matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason })
                if reason.contains(missing.group().unwrap())),
                "{}",
                report.render()
            );
        }
    }
}

#[tokio::test]
async fn app_readers_correct_runner_passes_all_cases() {
    let report = run(&admission_subject(Defects {
        declare_app_readers: true,
        ..Defects::default()
    }))
    .await;
    for name in APP_READER_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

/// `also_fails` names cases outside the app-reader group that the same
/// defect must fail too.
async fn app_reader_fault(defects: Defects, expected: &str, also_fails: &[&str]) {
    let report = run(&admission_subject(Defects {
        declare_app_readers: true,
        ..defects
    }))
    .await;
    assert!(!failed(&report, expected).is_empty());
    for name in APP_READER_CASES
        .iter()
        .filter(|name| **name != expected && !also_fails.contains(name))
    {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
    }
    let mut allowed = vec![expected];
    allowed.extend_from_slice(also_fails);
    assert_none_failed_but(&report, &allowed);
}

#[tokio::test]
async fn app_readers_rejecting_listed_reader_fails_by_name() {
    // The head_sender case lists its two plan senders as readers on a runner
    // declaring app_readers, so refusing a listed reader fails it as well.
    app_reader_fault(
        Defects {
            app_readers_reject_listed: true,
            ..Defects::default()
        },
        APP_READER_CASES[0],
        &[
            "head_sender_is_callers_effective_grant",
            "app_readers_all_reads",
        ],
    )
    .await;
}

#[tokio::test]
async fn app_readers_admitting_unlisted_reader_fails_by_name() {
    app_reader_fault(
        Defects {
            app_readers_admit_unlisted: true,
            ..Defects::default()
        },
        APP_READER_CASES[1],
        &["app_readers_all_reads"],
    )
    .await;
}

#[tokio::test]
async fn app_readers_forgetting_one_read_fails_by_name() {
    use cortexkit_role_llm_runner::ops;
    for op in [
        ops::SESSION_OUTLINE,
        ops::SESSION_MEDIA_READ,
        ops::SESSION_PLAN_VIEW,
    ] {
        for forgotten in [None, Some(op)] {
            let mut subject = admission_subject(Defects {
                declare_app_readers: true,
                app_readers_forgotten_read: forgotten,
                ..Defects::default()
            });
            subject.capabilities.extend([
                Capability::ReadDisplayFacts,
                Capability::HistoryDisplay,
                Capability::SessionOutline,
                Capability::Attachments,
                Capability::PlanView,
            ]);
            let report = run_only(&subject, "app_readers_all_reads").await;
            if forgotten.is_some() {
                assert!(
                    failed(&report, "app_readers_all_reads").contains(op),
                    "{report:?}"
                );
            } else {
                assert_eq!(
                    report.outcome("app_readers_all_reads"),
                    Some(&CaseOutcome::Passed),
                    "{}",
                    report.render()
                );
            }
        }
    }
}

#[tokio::test]
async fn app_readers_allowing_reader_send_fails_by_name() {
    app_reader_fault(
        Defects {
            app_readers_reader_can_send: true,
            ..Defects::default()
        },
        APP_READER_CASES[2],
        &[],
    )
    .await;
}

const RUN_READ_CASES: &[&str] = &[
    "app_readers_listed_reader_gets_run_answers",
    "app_readers_unlisted_reader_refused_run_answers",
    "app_readers_sender_gets_only_runs_it_opened",
    "app_readers_awaited_account_hidden",
];

fn run_reads_subject(run_reads: Option<&'static str>, account: &'static str) -> FakeSubject {
    let mut subject = admission_subject(Defects {
        declare_app_readers: true,
        run_reads,
        awaited_account: Some(account),
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::RunToolCalls);
    subject.capabilities.insert(Capability::RunStatus);
    subject.advertise_status = true;
    subject
}

#[tokio::test]
async fn run_reads_correct_runner_passes_all_cases() {
    let report = run(&run_reads_subject(None, "valid")).await;
    for name in RUN_READ_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn run_reads_faulty_runners_fail_by_name() {
    let [listed, unlisted, sender, account] = RUN_READ_CASES else {
        unreachable!()
    };
    for (run_reads, awaited, failing, text) in [
        (
            Some("every_caller"),
            "valid",
            &[*unlisted, *sender][..],
            "not refused",
        ),
        (
            Some("tool_calls_open"),
            "valid",
            &[*unlisted, *sender],
            "run.tool_calls",
        ),
        (
            Some("listed_refused"),
            "valid",
            &[*listed, *account],
            "scope_owner_mismatch",
        ),
        (
            Some("opener_refused"),
            "valid",
            &[*sender],
            "for the run that its send opened",
        ),
        (
            Some("steerer_admitted"),
            "valid",
            &[*sender],
            "for a run that it only steered",
        ),
        (
            Some("every_sender"),
            "valid",
            &[*sender],
            "for the owner's run",
        ),
        (
            Some("unknown_run_first"),
            "valid",
            &[*unlisted],
            "for a run that doesn't exist",
        ),
        (None, "empty", &[*account], "person.on"),
        (None, "person_dropped", &[*account], "expected Some"),
        (
            None,
            "hidden_from_listed",
            &[*account],
            "the listed reader's session.head",
        ),
        (
            None,
            "session.head",
            &[*account],
            "session.head carries awaits.person.on",
        ),
        (
            None,
            "run.status",
            &[*account],
            "run.status carries awaits.person.on",
        ),
        (
            None,
            "run.result",
            &[*account],
            "run.result carries awaits.person.on",
        ),
        (
            None,
            "session.subscribe",
            &[*account],
            "session.subscribe carries awaits.person.on",
        ),
    ] {
        let report = run(&run_reads_subject(run_reads, awaited)).await;
        for name in failing {
            let reason = failed(&report, name);
            assert!(
                reason.contains(text),
                "{name} {run_reads:?} {awaited}: {reason}"
            );
        }
        assert_none_failed_but(&report, failing);
    }
}

#[tokio::test]
async fn run_reads_without_groups_or_fixtures_are_inapplicable() {
    let undeclared = run(&admission_subject(Defects::default())).await;
    for name in RUN_READ_CASES {
        assert!(
            matches!(undeclared.outcome(name), Some(CaseOutcome::Inapplicable { reason })
                if reason == "runner does not declare app_readers"),
            "{}",
            undeclared.render()
        );
    }
    // An adapter written before the hook compiles unchanged and isn't judged.
    let no_hook = run(&admission_subject(Defects {
        declare_app_readers: true,
        ..Defects::default()
    }))
    .await;
    assert!(
        matches!(no_hook.outcome("app_readers_awaited_account_hidden"), Some(CaseOutcome::Inapplicable { reason })
            if reason.contains("prepare_awaited_account")),
        "{}",
        no_hook.render()
    );
}

const SEALED_FORMAT_CASES: &[&str] = &[
    "sealed_history_formats_cover_reads",
    "sealed_history_head_and_freeze_formats_agree",
];

fn sealed_formats_subject(mode: &'static str) -> FakeSubject {
    FakeSubject::new(Defects {
        sealed_formats: Some(mode),
        ..Defects::default()
    })
}

#[tokio::test]
async fn sealed_formats_correct_runner_passes_and_undeclared_is_inapplicable() {
    let report = run(&sealed_formats_subject("valid")).await;
    for name in SEALED_FORMAT_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);

    let undeclared = run(&FakeSubject::new(Defects::default())).await;
    for name in SEALED_FORMAT_CASES {
        assert!(
            matches!(undeclared.outcome(name), Some(CaseOutcome::Inapplicable { reason })
                if reason == "runner does not declare sealed_history"),
            "{}",
            undeclared.render()
        );
    }
    let no_hook = run(&sealed_formats_subject("no_hook")).await;
    assert!(
        matches!(no_hook.outcome(SEALED_FORMAT_CASES[1]), Some(CaseOutcome::Inapplicable { reason })
            if reason.contains("prepare_sealed_move")),
        "{}",
        no_hook.render()
    );
    assert_none_failed_but(&no_hook, &[]);
}

#[tokio::test]
async fn sealed_formats_faulty_runners_fail_by_name() {
    let [cover, agree] = SEALED_FORMAT_CASES else {
        unreachable!()
    };
    for (mode, name, text) in [
        ("describe_without_formats", cover, "has no formats"),
        ("head_without_formats", agree, "has no sealed_formats"),
        ("freeze_without_formats", agree, "without formats"),
        ("freeze_names_more", agree, "row/v5"),
        ("freeze_names_less", agree, "session.head names the formats"),
        (
            "own_store_left_out",
            agree,
            "no list for the store \"maple\"",
        ),
        (
            "part_store_left_out",
            agree,
            "no list for the store \"cedar\"",
        ),
    ] {
        let report = run(&sealed_formats_subject(mode)).await;
        let reason = failed(&report, name);
        assert!(reason.contains(text), "{mode}: {reason}");
        assert_none_failed_but(&report, &[*name]);
    }
    // An invalid describe answer stops every case that reads it, so only the
    // named case is checked.
    let report = run(&sealed_formats_subject("describe_store_left_out")).await;
    let reason = failed(&report, cover);
    assert!(
        reason.contains("invalid_sealed_history") && reason.contains("cedar"),
        "{reason}"
    );
}

#[tokio::test]
async fn app_readers_undeclared_group_is_inapplicable_by_name() {
    let report = run(&admission_subject(Defects::default())).await;
    for name in APP_READER_CASES {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason })
            if reason == "runner does not declare app_readers"),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn refresh_sender_acceptance_immediately_only_runner_passes() {
    let report = run(&admission_subject(Defects {
        states_only_immediately: true,
        ..Defects::default()
    }))
    .await;
    for name in ADMISSION_REFRESH_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn admission_named_route_fixture_absent_is_inapplicable_by_name() {
    let mut subject = admission_subject(Defects {
        declare_app_readers: true,
        ..Defects::default()
    });
    subject.head_sender_fixtures = false;
    let report = run(&subject).await;
    for name in ADMISSION_REFRESH_CASES.iter().chain(APP_READER_CASES) {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason })
            if reason == "adapter supplies no named-principal routes"),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn head_sender_omitted_everywhere_fails_by_name() {
    head_sender_defect(
        Defects {
            head_sender_omitted: true,
            ..Defects::default()
        },
        Some("A head.sender None"),
    )
    .await;
}

#[tokio::test]
async fn head_sender_undeclared_group_is_inapplicable_by_name() {
    let mut subject = declaring(Capability::DeliveryOrder, Defects::default());
    subject.head_sender_fixtures = true;
    subject.head_sender_group = false;
    let report = run(&subject).await;
    assert!(
        matches!(report.outcome("head_sender_is_callers_effective_grant"), Some(CaseOutcome::Inapplicable { reason }) if reason == "runner does not declare head_sender"),
        "{}",
        report.render()
    );
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn head_sender_ignoring_caller_fails_by_name() {
    head_sender_defect(
        Defects {
            head_sender_ignores_caller: true,
            ..Defects::default()
        },
        Some("B head.sender"),
    )
    .await;
}

#[tokio::test]
async fn head_sender_absent_owner_fails_by_name() {
    head_sender_defect(
        Defects {
            head_sender_owner_absent: true,
            ..Defects::default()
        },
        Some("owner head.sender"),
    )
    .await;
}

#[tokio::test]
async fn head_sender_grant_for_unnamed_caller_fails_by_name() {
    head_sender_defect(
        Defects {
            head_sender_grant_for_unnamed_caller: true,
            ..Defects::default()
        },
        Some("unnamed caller head.sender"),
    )
    .await;
}

#[tokio::test]
async fn head_sender_ungranted_idle_start_fails_by_name() {
    head_sender_defect(
        Defects {
            head_sender_a_idle_start: true,
            ..Defects::default()
        },
        Some("A head.sender"),
    )
    .await;
}

#[tokio::test]
async fn head_sender_default_hook_is_inapplicable() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    assert!(
        matches!(report.outcome("head_sender_is_callers_effective_grant"), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("two-identity"))
    );
}

#[tokio::test]
async fn head_sender_respects_supported_mode_narrowing() {
    for modes in [vec!["idle_start".into()], vec!["steer".into()]] {
        let mut subject = declaring(Capability::DeliveryOrder, Defects::default());
        subject.head_sender_fixtures = true;
        subject.delivery_order_modes = Some(modes);
        let report = run(&subject).await;
        assert_eq!(
            report.outcome("head_sender_is_callers_effective_grant"),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
    }
}

async fn session_usage_defect(defects: Defects, expected: Option<&str>) {
    let mut subject = declaring(Capability::SessionUsage, defects);
    subject.capabilities.insert(Capability::RunUsage);
    let report = run(&subject).await;
    for name in SESSION_USAGE_CASES {
        if Some(*name) == expected {
            failed(&report, name);
        } else {
            assert_eq!(
                report.outcome(name),
                Some(&CaseOutcome::Passed),
                "{name}: {}",
                report.render()
            );
        }
    }
}

#[tokio::test]
async fn session_usage_correct_runner_passes() {
    session_usage_defect(Defects::default(), None).await;
}

#[tokio::test]
async fn session_usage_wrong_sum_fails_by_name() {
    session_usage_defect(
        Defects {
            session_usage_sum_wrong: true,
            ..Defects::default()
        },
        Some("session_usage_sums_runs_since_first"),
    )
    .await;
}

#[tokio::test]
async fn session_usage_wrong_since_fails_by_name() {
    session_usage_defect(
        Defects {
            session_usage_since_wrong: true,
            ..Defects::default()
        },
        Some("session_usage_sums_runs_since_first"),
    )
    .await;
}

#[tokio::test]
async fn session_usage_reset_after_rewind_fails_by_name() {
    session_usage_defect(
        Defects {
            session_usage_reset_on_rewind: true,
            ..Defects::default()
        },
        Some("session_usage_rewind_never_decreases"),
    )
    .await;
}

#[tokio::test]
async fn session_usage_unknown_zero_fails_by_name() {
    session_usage_defect(
        Defects {
            session_usage_unknown_zero: true,
            ..Defects::default()
        },
        Some("session_usage_unknown_fields_absent"),
    )
    .await;
}

#[tokio::test]
async fn session_usage_plan_model_fails_by_name() {
    session_usage_defect(
        Defects {
            head_model_from_plan: true,
            ..Defects::default()
        },
        Some("head_model_reflects_recorded_switch"),
    )
    .await;
}

#[tokio::test]
async fn head_default_variant_alongside_explicit_variant_fails_by_name() {
    let report = run(&FakeSubject::new(Defects {
        head_model_variant_conflict: true,
        ..Defects::default()
    }))
    .await;
    assert_eq!(
        failed(&report, "head_has_no_bodies"),
        "session.head.model includes both variant and default_variant"
    );
}

const SEND_STATUS_PREFIXES: &[&str] = &["send_status_"];

const QUEUED_TURN_RECEIPT: &str = "queued_send_turn_receipt";
const IMMEDIATE_TURN_RECEIPT: &str = "immediate_send_turn_receipt";
const INTERRUPT_TURN_RECEIPT: &str = "immediate_interrupt_turn_receipt";
const IDLE_START_TURN_RECEIPT: &str = "immediate_idle_start_turn_receipt";
const STEER_WAITS_FOR_STEP: &str = "steer_list_receipt_waits_for_step";
const TURN_RECEIPT_CASES: &[&str] = &[
    QUEUED_TURN_RECEIPT,
    IMMEDIATE_TURN_RECEIPT,
    INTERRUPT_TURN_RECEIPT,
    IDLE_START_TURN_RECEIPT,
    STEER_WAITS_FOR_STEP,
];

/// A fake declaring `send_status` and `interrupt` besides its defaults, so
/// every receipt case runs and reads both answers.
fn receipting(defects: Defects) -> FakeSubject {
    let mut subject = declaring(Capability::SendStatus, defects);
    subject.capabilities.insert(Capability::Interrupt);
    subject
}

#[tokio::test]
async fn send_turn_receipt_accepts_queued_and_immediate_receipts() {
    let report = run(&receipting(Defects::default())).await;
    for case in TURN_RECEIPT_CASES {
        assert_eq!(
            report.outcome(case),
            Some(&CaseOutcome::Passed),
            "{case}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn send_turn_receipt_is_inapplicable_without_required_groups() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    assert_eq!(
        report.outcome(QUEUED_TURN_RECEIPT),
        Some(&CaseOutcome::Inapplicable {
            reason: "missing groups: send_status".into()
        }),
    );
    assert_eq!(
        report.outcome(INTERRUPT_TURN_RECEIPT),
        Some(&CaseOutcome::Inapplicable {
            reason: "missing groups: interrupt".into()
        }),
    );
    // Without send_status these cases read the send's own answers only.
    for case in [
        IMMEDIATE_TURN_RECEIPT,
        IDLE_START_TURN_RECEIPT,
        STEER_WAITS_FOR_STEP,
    ] {
        assert_eq!(
            report.outcome(case),
            Some(&CaseOutcome::Passed),
            "{case}\n{}",
            report.render()
        );
    }

    let mut subject = receipting(Defects::default());
    subject.capabilities.remove(&Capability::Retract);
    subject.capabilities.remove(&Capability::TranscriptReads);
    let report = run(&subject).await;
    assert_eq!(
        report.outcome(QUEUED_TURN_RECEIPT),
        Some(&CaseOutcome::Inapplicable {
            reason: "missing groups: retract, transcript_reads".into()
        }),
    );
    for case in [
        IMMEDIATE_TURN_RECEIPT,
        INTERRUPT_TURN_RECEIPT,
        IDLE_START_TURN_RECEIPT,
        STEER_WAITS_FOR_STEP,
    ] {
        assert_eq!(
            report.outcome(case),
            Some(&CaseOutcome::Inapplicable {
                reason: "missing groups: transcript_reads".into()
            }),
            "{case}"
        );
    }
}

#[tokio::test]
async fn send_turn_receipt_rejects_earlier_run_in_resend() {
    wrong_turn_receipt(
        fake::SendTurnReceipt::ResendEarlierRun,
        QUEUED_TURN_RECEIPT,
        "exact re-send answered delivered",
    )
    .await;
}

#[tokio::test]
async fn send_turn_receipt_rejects_earlier_run_in_status() {
    wrong_turn_receipt(
        fake::SendTurnReceipt::StatusEarlierRun,
        QUEUED_TURN_RECEIPT,
        "session.send_status answered delivered",
    )
    .await;
}

#[tokio::test]
async fn send_turn_receipt_rejects_wrong_immediate_run() {
    wrong_turn_receipt(
        fake::SendTurnReceipt::ImmediateWrongRun,
        IMMEDIATE_TURN_RECEIPT,
        "a plain send to an idle session answered delivered Some",
    )
    .await;
}

#[tokio::test]
async fn send_turn_receipt_rejects_an_immediate_start_without_receipt() {
    wrong_turn_receipt(
        fake::SendTurnReceipt::ImmediateOmitted,
        IMMEDIATE_TURN_RECEIPT,
        "a plain send to an idle session answered delivered None",
    )
    .await;
}

#[tokio::test]
async fn send_turn_receipt_rejects_an_immediate_status_without_receipt() {
    wrong_turn_receipt(
        fake::SendTurnReceipt::ImmediateStatusOmitted,
        IMMEDIATE_TURN_RECEIPT,
        "session.send_status of a plain send to an idle session answered delivered None",
    )
    .await;
}

#[tokio::test]
async fn send_turn_receipt_rejects_an_idle_interrupt_answered_as_a_step() {
    wrong_turn_receipt(
        fake::SendTurnReceipt::InterruptStep,
        INTERRUPT_TURN_RECEIPT,
        "an interrupt send to an idle session answered delivered Some(",
    )
    .await;
}

#[tokio::test]
async fn send_turn_receipt_rejects_an_idle_start_list_without_receipt() {
    wrong_turn_receipt(
        fake::SendTurnReceipt::IdleStartOmitted,
        IDLE_START_TURN_RECEIPT,
        "a [steer, idle_start] list sent to an idle session answered delivered None",
    )
    .await;
}

#[tokio::test]
async fn send_turn_receipt_rejects_a_steer_receipt_before_its_step() {
    wrong_turn_receipt(
        fake::SendTurnReceipt::SteerStepBeforeDelivery,
        STEER_WAITS_FOR_STEP,
        "a [steer, idle_start] list sent while a run waits on a held call answered delivered \
         Some(",
    )
    .await;
}

#[tokio::test]
async fn retry_receipt_fixture_does_not_replace_the_immediate_turn_receipt() {
    let report = run(&FakeSubject::new(Defects {
        retry_delivered_unknown_then_step: true,
        send_turn_receipt: Some(fake::SendTurnReceipt::ImmediateWrongRun),
        ..Defects::default()
    }))
    .await;
    for case in RETRY_REPLY_CASES {
        let reason = failed(&report, case);
        assert!(
            reason.contains("delivered changed from unknown to step"),
            "{case}: {reason}"
        );
    }
    let reason = failed(&report, IMMEDIATE_TURN_RECEIPT);
    assert!(reason.contains("another-run"), "{reason}");
}

/// With `mode`, `case` fails, its reason starting `says`, and no other case
/// fails. A step receipt where none belongs must be named in the reason.
async fn wrong_turn_receipt(mode: fake::SendTurnReceipt, case: &str, says: &str) {
    let report = run(&receipting(Defects {
        send_turn_receipt: Some(mode),
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, case);
    assert!(reason.starts_with(says), "{reason}");
    if matches!(
        mode,
        fake::SendTurnReceipt::InterruptStep | fake::SendTurnReceipt::SteerStepBeforeDelivery
    ) {
        assert!(reason.contains("\"step\""), "{reason}");
    }
    assert_none_failed_but(&report, &[case]);
}

/// The steer-receipt case that follows a delivered steer by re-sending it.
const RESEND_CASE: &str = "delivery_order_steer_receipt_durable_across_restart";
/// The same steer followed through `send.status`.
const STATUS_CASE: &str = "send_status_answers_as_a_resend_after_restart";
const UNKNOWN_SEND_CASE: &str = "send_status_unknown_send_refused";

/// The step-receipt case for a runner that does not declare `run_ops`.
const NO_RUN_OPS_STEER_CASE: &str = "steer_without_run_ops_reports_state_and_step";
/// The ordered-list declaration case, which is inapplicable when `steer` is declared.
const UNDECLARED_MODE_CASE: &str = "delivery_order_undeclared_mode_refused";
const DECLARED_MODES_CASE: &str = "delivery_order_declared_modes_respected";

fn steer_only_lists(defects: Defects) -> FakeSubject {
    let mut subject = declaring(Capability::DeliveryOrder, defects);
    subject.delivery_order_modes = Some(vec!["steer".into()]);
    subject
}

#[tokio::test]
async fn a_runner_advertising_only_steer_lists_passes() {
    let report = run(&steer_only_lists(Defects::default())).await;
    assert_passed(&report, DECLARED_MODES_CASE);
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn a_runner_advertising_unknown_delivery_order_modes_passes() {
    let mut subject = steer_only_lists(Defects::default());
    subject.delivery_order_modes = Some(vec!["steer".into(), "future_mode".into()]);
    let report = run(&subject).await;
    assert_passed(&report, DECLARED_MODES_CASE);
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn ignoring_delivery_order_modes_fails_by_name() {
    let report = run(&steer_only_lists(Defects {
        order_modes_ignored: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, DECLARED_MODES_CASE);
    assert!(reason.contains("delivery_unsupported"), "{reason}");
    assert_none_failed_but(&report, &[DECLARED_MODES_CASE]);
}

#[tokio::test]
async fn delivery_order_modes_case_is_inapplicable_without_the_member() {
    let report = run(&declaring(Capability::DeliveryOrder, Defects::default())).await;
    assert!(
        matches!(report.outcome(DECLARED_MODES_CASE), Some(CaseOutcome::Inapplicable { reason })
        if reason.contains("delivery_order_modes"))
    );
}

/// A fake that does not declare `run_ops`.
fn without_run_ops(defects: Defects) -> FakeSubject {
    let mut subject = FakeSubject::new(defects);
    subject.capabilities.remove(&Capability::RunOps);
    subject
}

/// A fake declaring `delivery_order`, `send_status` and `run_ops`.
fn following(defects: Defects) -> FakeSubject {
    let mut subject = declaring(Capability::DeliveryOrder, defects);
    subject.capabilities.insert(Capability::SendStatus);
    subject.capabilities.insert(Capability::RunOps);
    subject
}

/// No case but those in `failing` failed. Unlike [`assert_others_passed`],
/// a case the subject's groups make inapplicable is allowed.
fn assert_none_failed_but(report: &SuiteReport, failing: &[&str]) {
    for spec in CASES {
        if !failing.contains(&spec.name) {
            assert!(
                !matches!(report.outcome(spec.name), Some(CaseOutcome::Failed { .. })),
                "{}: {:?}",
                spec.name,
                report.outcome(spec.name)
            );
        }
    }
}
#[tokio::test]
async fn a_runner_answering_delivered_steers_durably_passes_the_follow_cases() {
    let report = run(&following(Defects::default())).await;
    for name in [RESEND_CASE, STATUS_CASE, UNKNOWN_SEND_CASE] {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

/// `send.status` that answers `pending` after a restart for a steer
/// delivered before it: only the status case fails, by name; a re-send,
/// answered from the durable record, still passes.
#[tokio::test]
async fn send_status_answering_pending_after_a_restart_fails_only_the_status_case() {
    let report = run(&following(Defects {
        send_status_pending_after_restart: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, STATUS_CASE);
    assert!(reason.contains("after the restart"), "{reason}");
    assert!(reason.contains("never pending again"), "{reason}");
    assert_none_failed_but(&report, &[STATUS_CASE]);
    assert_passed(&report, RESEND_CASE);
    assert_passed(&report, UNKNOWN_SEND_CASE);
}

/// A faithful runner without `run_ops` answers a steer with the turn state
/// and a step receipt, without a run id.
#[tokio::test]
async fn a_runner_without_run_ops_answers_with_run_state_and_step_receipt() {
    let report = run(&without_run_ops(Defects::default())).await;
    assert_passed(&report, NO_RUN_OPS_STEER_CASE);
    assert_none_failed_but(&report, &[]);
}

/// The fake defect supplies `state: "step"` on a delivered steer; only the
/// no-`run_ops` receipt case must fail, by its report name.
#[tokio::test]
async fn a_steer_reply_with_state_step_fails_only_the_no_run_ops_case() {
    let report = run(&without_run_ops(Defects {
        steer_reply_state_step: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, NO_RUN_OPS_STEER_CASE);
    assert!(reason.contains("not active or finished"), "{reason}");
    assert_none_failed_but(&report, &[NO_RUN_OPS_STEER_CASE]);
}

/// A delivered steer answered without the run it joined while the fake
/// declares `run_ops`: both follow cases, the list-steer receipt case and the
/// promotion receipt check must reject the missing run, and nothing else
/// fails.
#[tokio::test]
async fn a_delivered_steer_without_its_run_while_declaring_run_ops_fails_both_follow_cases() {
    let report = run(&following(Defects {
        delivered_steer_without_run_id: true,
        ..Defects::default()
    }))
    .await;
    for name in [RESEND_CASE, STATUS_CASE] {
        let reason = failed(&report, name);
        // The case's session runs its opening turn as run-1 and the held
        // turn the steer joins as run-2.
        assert!(
            reason.contains("answered run_id None, not run-2, the run the steer joined"),
            "{name}: {reason}"
        );
    }
    let reason = failed(&report, "send_promote_active_next_step");
    assert!(
        reason.contains("expected a step receipt") && reason.contains("run_id: None"),
        "{reason}"
    );
    // That case's session also runs its opening turn as run-1 and the held
    // turn the list steer joins as run-2.
    let reason = failed(&report, STEER_WAITS_FOR_STEP);
    assert!(
        reason.contains("answered run_id None; expected Some(\"run-2\")"),
        "{reason}"
    );
    assert_none_failed_but(
        &report,
        &[
            RESEND_CASE,
            STATUS_CASE,
            "send_promote_active_next_step",
            STEER_WAITS_FOR_STEP,
        ],
    );
    assert_passed(&report, UNKNOWN_SEND_CASE);
}

#[tokio::test]
async fn without_send_status_its_cases_skip_by_name_and_the_resend_case_still_runs() {
    let report = run(&declaring(Capability::DeliveryOrder, Defects::default())).await;
    for name in cases_of(SEND_STATUS_PREFIXES) {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Skipped {
                missing: vec![Capability::SendStatus]
            }),
            "{name}"
        );
    }
    assert_eq!(report.outcome(RESEND_CASE), Some(&CaseOutcome::Passed));
}

#[tokio::test]
async fn a_faithful_usage_runner_passes_the_usage_cases() {
    only_these_fail(
        Capability::RunUsage,
        USAGE_PREFIXES,
        Defects::default(),
        &[],
    )
    .await;
}

#[tokio::test]
async fn run_usage_stopped_step_case_rejects_missing_model_estimate_by_name() {
    let name = STOPPED_RUN_USAGE_CASE;
    for broken in [false, true] {
        let mut subject = declaring(
            Capability::RunUsage,
            Defects {
                stopped_usage_model_omits_estimated: broken,
                ..Defects::default()
            },
        );
        subject.capabilities.insert(Capability::RunStatus);
        subject.advertise_status = true;
        let report = run(&subject).await;
        if broken {
            assert!(failed(&report, name).contains("not consistent with one stopped step"));
        } else {
            assert_eq!(
                report.outcome(name),
                Some(&CaseOutcome::Passed),
                "{}",
                report.render()
            );
        }
    }
}

#[tokio::test]
async fn stopped_step_cases_are_inapplicable_without_cancellation_or_a_stream_hold() {
    let mut subject = declaring(
        Capability::RunUsage,
        Defects {
            no_model_stream_hold: true,
            ..Defects::default()
        },
    );
    subject.capabilities.insert(Capability::StepEvents);
    let no_hold = run(&subject).await;
    subject.capabilities.remove(&Capability::RunCancel);
    let no_cancel = run(&subject).await;
    for (report, reason) in [
        (
            &no_hold,
            "the adapter cannot hold a model answer mid-stream",
        ),
        (&no_cancel, "run_cancel is not declared"),
    ] {
        for name in [STOPPED_STEP_EVENT_CASE, STOPPED_RUN_USAGE_CASE] {
            assert_eq!(
                report.outcome(name),
                Some(&CaseOutcome::Inapplicable {
                    reason: reason.into()
                }),
                "{name}\n{}",
                report.render()
            );
        }
    }
}

/// A runner that writes `reasoning_tokens: 0` where no step reported any: the
/// usage case must say the total is absent, never 0.
#[tokio::test]
async fn run_usage_total_nobody_reported_as_zero_fails_by_name() {
    only_these_fail(
        Capability::RunUsage,
        USAGE_PREFIXES,
        Defects {
            usage_absent_reasoning_as_zero: true,
            ..Defects::default()
        },
        &[(
            "run_usage_counts_reported_steps",
            "reports reasoning_tokens as 0, but the scripted model reported no reasoning_tokens",
        )],
    )
    .await;
}

/// Reasoning is a breakdown of output, never a count added to it: a runner
/// that bills it as extra output reports more output than the provider did,
/// and the usage case must say so by name.
#[tokio::test]
async fn run_usage_reasoning_billed_on_top_of_output_fails_by_name() {
    only_these_fail(
        Capability::RunUsage,
        USAGE_PREFIXES,
        Defects {
            usage_reasoning_added_to_output: true,
            ..Defects::default()
        },
        &[(
            "run_usage_counts_reported_steps",
            "output_tokens Some(39), but the scripted model reported Some(32)",
        )],
    )
    .await;
}

#[tokio::test]
async fn run_status_carries_the_same_usage_as_run_result() {
    let mut subject = declaring(Capability::RunUsage, Defects::default());
    subject.capabilities.insert(Capability::RunStatus);
    subject.advertise_status = true;
    let report = run(&subject).await;
    assert_passed(&report, "run_usage_counts_reported_steps");
}

async fn cache_write_split_defect_fails_by_name(partial: bool, by_model: bool) {
    only_these_fail(
        Capability::RunUsage,
        USAGE_PREFIXES,
        Defects {
            usage_partial_cache_write_split: partial,
            usage_non_summing_cache_write_split: !partial,
            usage_model_cache_write_split: by_model,
            ..Defects::default()
        },
        &[("run_usage_counts_reported_steps", "cache-write split")],
    )
    .await;
}

#[tokio::test]
async fn run_usage_partial_cache_write_split_fails_by_name() {
    cache_write_split_defect_fails_by_name(true, false).await;
}

#[tokio::test]
async fn run_usage_non_summing_cache_write_split_fails_by_name() {
    cache_write_split_defect_fails_by_name(false, false).await;
}

#[tokio::test]
async fn run_usage_partial_model_cache_write_split_fails_by_name() {
    cache_write_split_defect_fails_by_name(true, true).await;
}

#[tokio::test]
async fn run_usage_non_summing_model_cache_write_split_fails_by_name() {
    cache_write_split_defect_fails_by_name(false, true).await;
}

/// A host turn that creates no run fails the adopt host-turn case by name.
#[tokio::test]
async fn host_turns_are_runs_and_one_without_a_run_fails_by_name() {
    let report = run(&declaring(Capability::Adopt, Defects::default())).await;
    assert_passed(&report, "adopt_host_turn_is_a_run");
    let report = run(&declaring(
        Capability::Adopt,
        Defects {
            host_turns_without_run: true,
            ..Defects::default()
        },
    ))
    .await;
    let reason = failed(&report, "adopt_host_turn_is_a_run");
    assert!(
        reason.contains("a turn the host starts is a run"),
        "{reason}"
    );
}

/// A gone part in a template's `part_tag` slot is refused by name.
#[tokio::test]
async fn a_template_naming_a_gone_part_is_refused_and_accepting_it_fails_by_name() {
    only_these_fail(
        Capability::DeliveryOrder,
        ORDER_PREFIXES,
        Defects::default(),
        &[],
    )
    .await;
    only_these_fail(
        Capability::DeliveryOrder,
        ORDER_PREFIXES,
        Defects {
            order_template_part_gone_accepted: true,
            ..Defects::default()
        },
        &[("delivery_order_template_part_gone_refused", "not refused")],
    )
    .await;
}

#[tokio::test]
async fn a_runner_listing_tool_calls_passes_and_reversed_order_fails_by_name() {
    only_these_fail(
        Capability::RunToolCalls,
        TOOL_CALL_PREFIXES,
        Defects::default(),
        &[],
    )
    .await;
    only_these_fail(
        Capability::RunToolCalls,
        TOOL_CALL_PREFIXES,
        Defects {
            run_tool_calls_reversed: true,
            ..Defects::default()
        },
        &[("run_tool_calls_listed_in_dispatch_order", "dispatch order")],
    )
    .await;
}

#[tokio::test]
async fn tool_outcome_continues_turn_rejects_interrupted_runs_by_name() {
    let name = "tool_outcome_continues_turn";
    let report = run(&declaring(Capability::RunToolCalls, Defects::default())).await;
    assert_passed(&report, name);
    let report = run(&declaring(
        Capability::RunToolCalls,
        Defects {
            tool_outcome_interrupts_run: true,
            ..Defects::default()
        },
    ))
    .await;
    let reason = failed(&report, name);
    eprintln!("FAIL {name}: {reason}");
    assert!(
        reason.contains("provider error: run ended interrupted"),
        "{reason}"
    );
    assert!(
        reason.contains("cut-off reply: run ended interrupted"),
        "{reason}"
    );
    assert_none_failed_but(&report, &[name]);
}

#[tokio::test]
async fn a_runner_honouring_delivery_order_passes_its_cases() {
    only_these_fail(
        Capability::DeliveryOrder,
        ORDER_PREFIXES,
        Defects::default(),
        &[],
    )
    .await;
}

#[tokio::test]
async fn a_delivery_order_runner_checks_declared_list_modes() {
    let report = run(&delivery_order_without_steer(Defects::default())).await;
    assert_passed(&report, UNDECLARED_MODE_CASE);
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn queuing_a_list_with_no_declared_mode_fails_by_name() {
    let report = run(&delivery_order_without_steer(Defects {
        order_undeclared_modes_queued: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, UNDECLARED_MODE_CASE);
    assert!(reason.contains("delivery_unsupported"), "{reason}");
    assert_none_failed_but(&report, &[UNDECLARED_MODE_CASE]);
}

#[tokio::test]
async fn a_delivery_order_send_pending_before_a_tool_result_can_be_retracted() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.insert(Capability::Retract);
    subject.capabilities.insert(Capability::DeliveryOrder);
    let report = run(&subject).await;
    assert_passed(&report, "delivery_order_retract_pending_tool_result");
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn without_turn_system_a_template_goes_out_as_the_same_text_at_user_authority() {
    let mut subject = declaring(Capability::DeliveryOrder, Defects::default());
    subject.turn_system = false;
    let report = run(&subject).await;
    for name in cases_of(ORDER_PREFIXES) {
        if !matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })) {
            assert_passed(&report, name);
        }
    }
}

#[tokio::test]
async fn a_runner_without_the_group_refuses_a_list_and_one_accepting_it_fails_by_name() {
    for faulty in [false, true] {
        let mut subject = FakeSubject::new(Defects {
            order_list_accepted_without_group: faulty,
            ..Defects::default()
        });
        subject.capabilities.remove(&Capability::DeliveryOrder);
        let report = run(&subject).await;
        if faulty {
            let reason = failed(&report, "delivery_order_list_refused_without_group");
            assert!(reason.contains("not refused"), "{reason}");
            assert_others_passed(&report, &["delivery_order_list_refused_without_group"]);
        } else {
            assert_eq!(
                report.outcome("delivery_order_list_refused_without_group"),
                Some(&CaseOutcome::Passed)
            );
        }
    }
}

#[tokio::test]
async fn a_template_send_with_a_string_delivery_accepted_fails_by_name() {
    only_these_fail(
        Capability::DeliveryOrder,
        ORDER_PREFIXES,
        Defects {
            order_members_without_list_accepted: true,
            ..Defects::default()
        },
        &[("delivery_order_members_without_list_refused", "not refused")],
    )
    .await;
}

#[tokio::test]
async fn a_list_without_idle_start_that_starts_a_run_fails_the_never_starts_case() {
    only_these_fail(
        Capability::DeliveryOrder,
        ORDER_PREFIXES,
        Defects {
            order_starts_runs_without_idle_start: true,
            ..Defects::default()
        },
        // Every other case that queues a steer on an idle session sees it
        // start a run too, and fails on what that run delivered.
        &[
            ("delivery_order_never_starts_a_run", "never start a run"),
            ("delivery_order_dedupe_supersedes_queued", "not superseded"),
            ("delivery_order_unnamed_sender_refused", "not steer"),
            (
                "delivery_order_template_renders_as_system",
                "not turn_system",
            ),
        ],
    )
    .await;
}

#[tokio::test]
async fn an_out_of_range_slot_rendered_as_system_fails_the_bad_slot_case() {
    only_these_fail(
        Capability::DeliveryOrder,
        ORDER_PREFIXES,
        Defects {
            order_template_slots_unchecked: true,
            ..Defects::default()
        },
        &[("delivery_order_bad_slot_refused", "not refused")],
    )
    .await;
}

#[tokio::test]
async fn an_unnamed_sender_accepted_fails_the_sender_case() {
    only_these_fail(
        Capability::DeliveryOrder,
        ORDER_PREFIXES,
        Defects {
            order_admits_any_sender: true,
            ..Defects::default()
        },
        &[("delivery_order_unnamed_sender_refused", "not refused")],
    )
    .await;
}

#[tokio::test]
async fn delivery_order_defects_each_fail_their_case() {
    for (defects, name, text) in [
        (
            Defects {
                order_dedupe_keeps_both: true,
                ..Defects::default()
            },
            "delivery_order_dedupe_supersedes_queued",
            "superseded",
        ),
        (
            Defects {
                order_expiry_ignored: true,
                ..Defects::default()
            },
            "delivery_order_expired_never_delivered",
            "expires_at_ms",
        ),
        (
            Defects {
                order_members_without_list_accepted: true,
                ..Defects::default()
            },
            "delivery_order_members_without_list_refused",
            "not refused",
        ),
    ] {
        only_these_fail(
            Capability::DeliveryOrder,
            ORDER_PREFIXES,
            defects,
            &[(name, text)],
        )
        .await;
    }
}

#[tokio::test]
async fn the_last_possible_mode_winning_fails_the_order_cases() {
    // Wherever two modes are possible at one boundary, the defect picks the
    // later one: the held tool result's boundary, and the template's.
    only_these_fail(
        Capability::DeliveryOrder,
        ORDER_PREFIXES,
        Defects {
            order_last_possible_mode: true,
            ..Defects::default()
        },
        &[
            ("delivery_order_first_possible_mode", "tool_result"),
            (
                "delivery_order_template_renders_as_system",
                "not turn_system",
            ),
        ],
    )
    .await;
}

#[tokio::test]
async fn datetime_samples_without_group_are_optional() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.remove(&Capability::TemplateDatetime);
    let report = run(&subject).await;
    let name = "delivery_order_datetime_samples";
    assert_eq!(
        report.outcome(name),
        Some(&CaseOutcome::Inapplicable {
            reason: "missing groups: template_datetime".into(),
        })
    );
    assert_passed(&report, name);
}

#[tokio::test]
async fn without_the_new_groups_their_cases_skip_by_name() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.remove(&Capability::DeliveryOrder);
    let report = run(&subject).await;
    // The default fake declares `tags`, which `compaction` requires, so
    // the optional groups below are left undeclared here.
    for (capability, prefixes) in [
        (Capability::RunToolCalls, TOOL_CALL_PREFIXES),
        (Capability::RunUsage, USAGE_PREFIXES),
        (Capability::SessionUsage, &["session_usage_"][..]),
        (Capability::DeliveryOrder, ORDER_PREFIXES),
        (Capability::SendStatus, SEND_STATUS_PREFIXES),
        (Capability::CallInputReceipt, &["call_input_receipt_"][..]),
    ] {
        // The one case that asks a runner without the group runs here.
        for name in cases_of(prefixes).into_iter().filter(|name| {
            !matches!(
                *name,
                "delivery_order_list_refused_without_group" | "delivery_order_datetime_samples"
            )
        }) {
            if name == STOPPED_RUN_USAGE_CASE {
                assert_eq!(
                    report.outcome(name),
                    Some(&CaseOutcome::Inapplicable {
                        reason: "run_usage is not declared".into()
                    })
                );
                continue;
            }
            assert!(
                matches!(report.outcome(name), Some(CaseOutcome::Skipped { missing }) if missing.contains(&capability)),
                "{name}: {:?}",
                report.outcome(name)
            );
        }
    }
}

#[tokio::test]
async fn a_read_serving_live_host_metadata_fails_the_stability_case() {
    let report = run(&FakeSubject::new(Defects {
        read_serves_live_host_metadata: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "read_stable_across_host_metadata_change");
    assert!(reason.contains("other entries"), "{reason}");
}

#[tokio::test]
async fn a_template_send_carrying_an_empty_prompt_accepted_fails_by_name() {
    only_these_fail(
        Capability::DeliveryOrder,
        ORDER_PREFIXES,
        Defects {
            order_template_with_empty_prompt_accepted: true,
            ..Defects::default()
        },
        &[("delivery_order_template_renders_as_system", "not refused")],
    )
    .await;
}

const RUN_PARAMETER_CASES: &[&str] = &[
    "max_steps_seals_pending_calls",
    "max_output_tokens_caps_response",
    "no_tools_offered_to_model",
    "no_tools_later_plan_send_refused",
    "temperature_reaches_model",
    "temperature_invalid_refused",
    "temperature_with_output_cap",
];

const SERVICE_TIER_CASES: &[&str] = &[
    "service_tier_unsupported_before_model",
    "service_tier_run_fixed",
    "service_tier_unknown_never_echoed",
];

fn tier_subject(defect: fake::ServiceTierDefect) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        service_tier: defect,
        ..Defects::default()
    });
    subject
        .capabilities
        .extend([Capability::ServiceTier, Capability::RunUsage]);
    subject
}

#[tokio::test]
async fn service_tier_contract_and_named_not_applicable_outcomes() {
    let report = run(&tier_subject(fake::ServiceTierDefect::None)).await;
    for name in SERVICE_TIER_CASES {
        let outcome = report.outcome(name);
        assert_eq!(outcome, Some(&CaseOutcome::Passed), "{name}: {outcome:?}");
    }
    assert_none_failed_but(&report, &[]);
    for subject in [
        FakeSubject::new(Defects::default()),
        tier_subject(fake::ServiceTierDefect::NoFixture),
    ] {
        let report = run(&subject).await;
        for name in SERVICE_TIER_CASES {
            assert!(
                matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
                "{name}: {}",
                report.render()
            );
        }
    }
}

async fn tier_fault(defect: fake::ServiceTierDefect, expected: &str) {
    let report = run(&tier_subject(defect)).await;
    let reason = failed(&report, expected);
    assert!(!reason.is_empty());
    assert_none_failed_but(&report, &[expected]);
    for name in SERVICE_TIER_CASES {
        if *name != expected {
            assert_passed(&report, name);
        }
    }
}

#[tokio::test]
async fn service_tier_faulty_runner_dispatches_before_refusal_fails_by_name() {
    tier_fault(
        fake::ServiceTierDefect::CallBeforeUnsupportedRefusal,
        SERVICE_TIER_CASES[0],
    )
    .await;
}

#[tokio::test]
async fn service_tier_faulty_runner_accepts_conflicting_steer_fails_by_name() {
    tier_fault(
        fake::ServiceTierDefect::AcceptConflictingSteer,
        SERVICE_TIER_CASES[1],
    )
    .await;
}

#[tokio::test]
async fn service_tier_faulty_runner_accepts_conflicting_list_steer_fails_by_name() {
    let report = run(&tier_subject(
        fake::ServiceTierDefect::AcceptConflictingListSteer,
    ))
    .await;
    let reason = failed(&report, "service_tier_run_fixed");
    assert!(
        reason.starts_with("list-form tier steer: ") && reason.ends_with(", not refused"),
        "{reason}"
    );
    assert_none_failed_but(&report, &["service_tier_run_fixed"]);
}

#[tokio::test]
async fn service_tier_queue_keeps_its_tier_without_steer() {
    let mut subject = tier_subject(fake::ServiceTierDefect::None);
    subject.capabilities.remove(&Capability::Steer);
    subject.capabilities.insert(Capability::SendStatus);
    let report = run(&subject).await;
    let outcome = report.outcome("service_tier_run_fixed");
    assert!(
        matches!(outcome, Some(CaseOutcome::PassedWithInapplicableRule { reason })
            if reason == "run_tier_fixed steer refusal: role.describe does not declare steer"),
        "service_tier_run_fixed: {outcome:?}"
    );

    let mut subject = tier_subject(fake::ServiceTierDefect::RejectConflictingQueue);
    subject.capabilities.remove(&Capability::Steer);
    let report = run(&subject).await;
    let reason = failed(&report, "service_tier_run_fixed");
    assert!(
        reason.contains("queued standard tier") && reason.contains("run_tier_fixed"),
        "{reason}"
    );
}

#[tokio::test]
async fn service_tier_queue_without_run_usage_skips_only_tier_observation() {
    let mut subject = tier_subject(fake::ServiceTierDefect::None);
    subject.capabilities.remove(&Capability::RunUsage);
    let report = run(&subject).await;
    let outcome = report.outcome("service_tier_run_fixed");
    assert!(
        matches!(outcome, Some(CaseOutcome::PassedWithInapplicableRule { reason })
            if reason == "applied tier observation: role.describe does not declare run_usage"),
        "service_tier_run_fixed: {outcome:?}"
    );

    for (defect, expected) in [
        (
            fake::ServiceTierDefect::AcceptConflictingSteer,
            "tier steer",
        ),
        (
            fake::ServiceTierDefect::RejectConflictingQueue,
            "queued standard tier",
        ),
    ] {
        let mut subject = tier_subject(defect);
        subject.capabilities.remove(&Capability::RunUsage);
        let report = run(&subject).await;
        let reason = failed(&report, "service_tier_run_fixed");
        assert!(reason.contains(expected), "{reason}");
    }
}

#[tokio::test]
async fn service_tier_faulty_runner_echoes_applied_as_served_fails_by_name() {
    tier_fault(
        fake::ServiceTierDefect::EchoServed,
        "service_tier_unknown_never_echoed",
    )
    .await;
}

fn run_parameters(defects: Defects) -> FakeSubject {
    let mut subject = FakeSubject::new(defects);
    subject.capabilities.extend([
        Capability::MaxSteps,
        Capability::MaxOutputTokens,
        Capability::Temperature,
        Capability::NoTools,
        Capability::RunUsage,
    ]);
    subject
}

#[tokio::test]
async fn declared_run_parameters_pass_all_cases() {
    let report = run(&run_parameters(Defects::default())).await;
    for name in RUN_PARAMETER_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}: {}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn undeclared_run_parameters_skip_each_case_by_name() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    for (name, missing) in [
        (RUN_PARAMETER_CASES[0], Capability::MaxSteps),
        (RUN_PARAMETER_CASES[1], Capability::MaxOutputTokens),
        (RUN_PARAMETER_CASES[2], Capability::NoTools),
        (RUN_PARAMETER_CASES[3], Capability::NoTools),
        (RUN_PARAMETER_CASES[4], Capability::Temperature),
        (RUN_PARAMETER_CASES[5], Capability::Temperature),
        (RUN_PARAMETER_CASES[6], Capability::Temperature),
    ] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Skipped { missing: names }) if names.contains(&missing)),
            "{name}: {:?}",
            report.outcome(name)
        );
        assert!(report.render().contains(&format!("SKIP {name}")));
    }
}

async fn run_parameter_break(defects: Defects, expected: &str, message: &str) {
    run_parameter_breaks(defects, &[(expected, message)]).await;
}

async fn run_parameter_breaks(defects: Defects, expected: &[(&str, &str)]) {
    let report = run(&run_parameters(defects)).await;
    for (name, message) in expected {
        let reason = failed(&report, name);
        assert!(reason.contains(message), "{name}: {reason}");
        println!("NON-VACUITY BREAK {name}: {reason}");
    }
    let names: Vec<_> = expected.iter().map(|(name, _)| *name).collect();
    assert_none_failed_but(&report, &names);
    for name in RUN_PARAMETER_CASES {
        if !names.contains(name) {
            assert_passed(&report, name);
        }
    }
}

#[tokio::test]
async fn ignoring_max_steps_fails_only_its_named_case() {
    run_parameter_break(
        Defects {
            max_steps_ignored: true,
            ..Defects::default()
        },
        RUN_PARAMETER_CASES[0],
        "expected max_steps",
    )
    .await;
}

#[tokio::test]
async fn unsealed_max_steps_fails_only_its_named_case() {
    run_parameter_break(
        Defects {
            max_steps_unsealed: true,
            ..Defects::default()
        },
        RUN_PARAMETER_CASES[0],
        "never-executed result",
    )
    .await;
}

#[tokio::test]
async fn ignoring_max_output_tokens_fails_output_cap_and_temperature_sibling_cases() {
    run_parameter_breaks(
        Defects {
            max_output_tokens_ignored: true,
            ..Defects::default()
        },
        &[
            (RUN_PARAMETER_CASES[1], "response exceeds cap"),
            (RUN_PARAMETER_CASES[6], "sibling output cap"),
        ],
    )
    .await;
}

#[tokio::test]
async fn ignoring_no_tools_fails_only_its_named_case() {
    run_parameter_break(
        Defects {
            no_tools_ignored: true,
            ..Defects::default()
        },
        RUN_PARAMETER_CASES[2],
        "suppression=true",
    )
    .await;
}

#[tokio::test]
async fn ignoring_later_plan_tools_fails_only_its_named_case() {
    run_parameter_break(
        Defects {
            late_plan_tools_ignored: true,
            ..Defects::default()
        },
        RUN_PARAMETER_CASES[3],
        "late plan tools",
    )
    .await;
}

async fn run_parameter_case(name: &str) {
    let report = run(&run_parameters(Defects::default())).await;
    assert_eq!(
        report.outcome(name),
        Some(&CaseOutcome::Passed),
        "{name}: {:?}",
        report.outcome(name)
    );
}

#[tokio::test]
async fn run_parameter_case_max_steps_seals_pending_calls() {
    run_parameter_case(RUN_PARAMETER_CASES[0]).await;
}

#[tokio::test]
async fn run_parameter_case_max_output_tokens_caps_response() {
    run_parameter_case(RUN_PARAMETER_CASES[1]).await;
}

#[tokio::test]
async fn run_parameter_case_no_tools_offered_to_model() {
    run_parameter_case(RUN_PARAMETER_CASES[2]).await;
}

#[tokio::test]
async fn run_parameter_case_no_tools_later_plan_send_refused() {
    run_parameter_case(RUN_PARAMETER_CASES[3]).await;
}

#[tokio::test]
async fn run_parameter_case_temperature_reaches_model() {
    run_parameter_case(RUN_PARAMETER_CASES[4]).await;
}

#[tokio::test]
async fn run_parameter_case_temperature_invalid_refused() {
    run_parameter_case(RUN_PARAMETER_CASES[5]).await;
}

#[tokio::test]
async fn run_parameter_case_temperature_with_output_cap() {
    run_parameter_case(RUN_PARAMETER_CASES[6]).await;
}

#[tokio::test]
async fn ignoring_temperature_fails_only_its_named_case() {
    run_parameter_break(
        Defects {
            temperature_ignored: true,
            ..Defects::default()
        },
        RUN_PARAMETER_CASES[4],
        "temperature 0",
    )
    .await;
}

#[tokio::test]
async fn accepting_invalid_temperature_fails_only_its_named_case() {
    run_parameter_break(
        Defects {
            temperature_invalid_accepted: true,
            ..Defects::default()
        },
        RUN_PARAMETER_CASES[5],
        "temperature refusal",
    )
    .await;
}

#[tokio::test]
async fn losing_temperature_beside_output_cap_fails_only_its_named_case() {
    run_parameter_break(
        Defects {
            temperature_with_output_cap_lost: true,
            ..Defects::default()
        },
        RUN_PARAMETER_CASES[6],
        "temperature 0",
    )
    .await;
}

#[tokio::test]
async fn no_tools_without_plan_session_support_skips_later_send_case_by_name() {
    let mut subject = declaring(Capability::NoTools, Defects::default());
    subject.without_plans = true;
    let report = run(&subject).await;
    let name = RUN_PARAMETER_CASES[3];
    assert!(
        matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("cannot create a fetch-plan session")),
        "{name}: {:?}",
        report.outcome(name)
    );
    assert!(report.render().contains(name));
}

const DIRECTIVE_CASES: &[&str] = &[
    "turn_directives_in",
    "turn_directives_note",
    "turn_directives_off",
    "turn_directives_max_steps_reports_none",
    "turn_directives_cancelled_reports_none",
    "turn_directives_not_requested_reports_none",
    "turn_directives_unknown_refused",
];

fn directing(defect: DirectiveDefect) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        directives: defect,
        ..Defects::default()
    });
    subject
        .capabilities
        .extend([Capability::TurnDirectives, Capability::MaxSteps]);
    subject
}

#[tokio::test]
async fn turn_directives_declared_cases_pass() {
    let report = run(&directing(DirectiveDefect::None)).await;
    for name in DIRECTIVE_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}: {}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn turn_directives_undeclared_skips_by_name() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    for name in DIRECTIVE_CASES {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Skipped { missing }) if missing.contains(&Capability::TurnDirectives)),
            "{name}: {:?}",
            report.outcome(name)
        );
        assert!(report.render().contains(&format!("SKIP {name}")));
    }
}

#[tokio::test]
async fn turn_directives_each_defect_fails_only_its_named_case() {
    for (defect, name) in [
        (DirectiveDefect::In, DIRECTIVE_CASES[0]),
        (DirectiveDefect::Note, DIRECTIVE_CASES[1]),
        (DirectiveDefect::Off, DIRECTIVE_CASES[2]),
        (DirectiveDefect::MaxSteps, DIRECTIVE_CASES[3]),
        (DirectiveDefect::Cancelled, DIRECTIVE_CASES[4]),
        (DirectiveDefect::Unrequested, DIRECTIVE_CASES[5]),
        (DirectiveDefect::Unknown, DIRECTIVE_CASES[6]),
    ] {
        let report = run(&directing(defect)).await;
        let reason = failed(&report, name);
        assert_none_failed_but(&report, &[name]);
        for other in DIRECTIVE_CASES {
            if *other != name {
                assert_eq!(
                    report.outcome(other),
                    Some(&CaseOutcome::Passed),
                    "{other}: {}",
                    report.render()
                );
            }
        }
        println!("NON-VACUITY BREAK {name}: {reason}; other directive cases passed");
    }
}

macro_rules! directive_case {
    ($test:ident, $case:literal) => {
        #[tokio::test]
        async fn $test() {
            let report = run(&directing(DirectiveDefect::None)).await;
            assert_eq!(
                report.outcome($case),
                Some(&CaseOutcome::Passed),
                "{}",
                report.render()
            );
        }
    };
}
directive_case!(turn_directives_case_in, "turn_directives_in");
directive_case!(turn_directives_case_note, "turn_directives_note");
directive_case!(turn_directives_case_off, "turn_directives_off");
directive_case!(
    turn_directives_case_max_steps_reports_none,
    "turn_directives_max_steps_reports_none"
);
directive_case!(
    turn_directives_case_cancelled_reports_none,
    "turn_directives_cancelled_reports_none"
);

#[tokio::test]
async fn turn_directives_cancelled_follows_pending_admission() {
    let mut subject = directing(DirectiveDefect::None);
    subject.pending_opening_send = true;
    subject.capabilities.insert(Capability::SendStatus);
    let name = "turn_directives_cancelled_reports_none";
    let current = Arc::clone(&subject.current_case);
    let options = SuiteOptions::new().with_progress(move |event| {
        *current.lock().unwrap() = match event {
            SuiteProgress::CaseStarted { case, .. } => Some(*case),
            _ => None,
        };
    });
    let dir = tempfile::tempdir().unwrap();
    let report = run_suite_with(&subject, dir.path(), options).await.unwrap();
    assert_feature_passed(&report, name);
    assert!(subject
        .route_calls
        .lock()
        .unwrap()
        .iter()
        .any(|(case, method)| {
            *case == Some(name) && method == cortexkit_role_llm_runner::ops::SESSION_SEND_STATUS
        }));
}

directive_case!(
    turn_directives_case_not_requested_reports_none,
    "turn_directives_not_requested_reports_none"
);
directive_case!(
    turn_directives_case_unknown_refused,
    "turn_directives_unknown_refused"
);

#[tokio::test]
async fn run_tool_calls_new_locations_pass() {
    let report = run(&declaring(Capability::RunToolCalls, Defects::default())).await;
    for name in [
        "run_tool_calls_positions_identify_siblings",
        "run_tool_calls_result_ordinal_tracks_storage",
    ] {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn run_tool_calls_embedded_layout_passes() {
    let report = run(&declaring(
        Capability::RunToolCalls,
        Defects {
            run_tool_calls_embedded_results: true,
            ..Defects::default()
        },
    ))
    .await;
    for name in cases_of(TOOL_CALL_PREFIXES) {
        assert_passed(&report, name);
    }
}

#[tokio::test]
async fn run_tool_calls_missing_request_arguments_after_release_fails_by_name() {
    let report = run(&declaring(
        Capability::RunToolCalls,
        Defects {
            run_tool_calls_omit_finished_arguments: true,
            ..Defects::default()
        },
    ))
    .await;
    let reason = failed(&report, "run_tool_calls_result_ordinal_tracks_storage");
    assert!(
        reason.contains("run.tool_calls names ordinal")
            && reason.contains("but that message does not hold them"),
        "{reason}"
    );
}

#[tokio::test]
async fn run_tool_calls_open_message_without_arguments_fails_by_name() {
    only_these_fail(
        Capability::RunToolCalls,
        TOOL_CALL_PREFIXES,
        Defects {
            run_tool_calls_open_message_without_arguments: true,
            ..Defects::default()
        },
        &[(
            "run_tool_calls_result_ordinal_tracks_storage",
            "but that message does not hold them",
        )],
    )
    .await;
}

#[tokio::test]
async fn swapped_tool_call_positions_fail_by_name() {
    only_these_fail(
        Capability::RunToolCalls,
        TOOL_CALL_PREFIXES,
        Defects {
            run_tool_calls_positions_swapped: true,
            ..Defects::default()
        },
        &[("run_tool_calls_positions_identify_siblings", "positions")],
    )
    .await;
}

#[tokio::test]
async fn open_tool_call_result_ordinal_fails_by_name() {
    only_these_fail(
        Capability::RunToolCalls,
        TOOL_CALL_PREFIXES,
        Defects {
            run_tool_calls_open_result_ordinal: true,
            ..Defects::default()
        },
        &[(
            "run_tool_calls_result_ordinal_tracks_storage",
            "no result_ordinal",
        )],
    )
    .await;
}

#[tokio::test]
async fn interrupt_reason_shutdown_survives_restart() {
    let report = run(&declaring(Capability::InterruptReason, Defects::default())).await;
    assert_eq!(
        report.outcome("interrupt_reason_shutdown_durable"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn interrupted_shutdown_without_reason_fails_by_name() {
    only_these_fail(
        Capability::InterruptReason,
        &["interrupt_reason_"],
        Defects {
            interrupt_shutdown_reason_missing: true,
            ..Defects::default()
        },
        &[("interrupt_reason_shutdown_durable", "runner_shutdown")],
    )
    .await;
}

#[tokio::test]
async fn interrupt_reason_undeclared_skips_by_name() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    assert!(
        matches!(report.outcome("interrupt_reason_shutdown_durable"), Some(CaseOutcome::Skipped { missing }) if missing == &[Capability::InterruptReason])
    );
}

#[tokio::test]
async fn zero_drain_stop_undeclared_skips_by_name() {
    let mut subject = declaring(Capability::InterruptReason, Defects::default());
    subject.capabilities.remove(&Capability::ZeroDrainStop);
    let report = run(&subject).await;
    assert!(
        matches!(report.outcome("interrupt_reason_shutdown_durable"), Some(CaseOutcome::Skipped { missing }) if missing == &[Capability::ZeroDrainStop])
    );
    assert_passed(&report, "restart_resumes_drained_call");
}

#[tokio::test]
async fn restart_resumes_drained_call() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    assert_passed(&report, "restart_resumes_drained_call");
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn shutdown_cases_follow_a_pending_send() {
    use cortexkit_role_llm_runner::ops;

    let cases = [
        "interrupt_reason_shutdown_durable",
        "restart_resumes_drained_call",
    ];
    for send_status in [true, false] {
        let mut subject = declaring(Capability::InterruptReason, Defects::default());
        subject.pending_opening_send = true;
        if send_status {
            subject.capabilities.insert(Capability::SendStatus);
        }
        let current = Arc::clone(&subject.current_case);
        let options = SuiteOptions::new().with_progress(move |event| {
            *current.lock().unwrap() = match event {
                SuiteProgress::CaseStarted { case, .. } => Some(*case),
                _ => None,
            };
        });
        let dir = tempfile::tempdir().unwrap();
        let report = run_suite_with(&subject, dir.path(), options).await.unwrap();
        assert_eq!(
            cases.map(|case| report.outcome(case)),
            [Some(&CaseOutcome::Passed); 2],
            "{cases:?} with send_status={send_status}"
        );
        let calls = subject.route_calls.lock().unwrap();
        for case in cases {
            assert_eq!(
                calls.iter().any(|(name, method)| {
                    *name == Some(case)
                        && matches!(method.as_str(), ops::SESSION_SEND_STATUS | ops::SEND_STATUS)
                }),
                send_status,
                "{case} with send_status={send_status}"
            );
        }
    }
}

#[tokio::test]
async fn shutdown_cases_check_send_awaits_by_name() {
    let cases = [
        "interrupt_reason_shutdown_durable",
        "restart_resumes_drained_call",
    ];
    for (wait, expected_failure) in [
        ("valid", None),
        (
            "wrong_party",
            Some("session.send send_awaits with reason runner_restart"),
        ),
        (
            "retained",
            Some("session.send_status still reports send_awaits after the send's run started"),
        ),
    ] {
        let mut subject = declaring(
            Capability::InterruptReason,
            Defects {
                shutdown_send_awaits: Some(wait),
                ..Defects::default()
            },
        );
        subject.capabilities.insert(Capability::SendStatus);
        let report = run(&subject).await;
        if let Some(expected_failure) = expected_failure {
            for case in cases {
                let reason = failed(&report, case);
                assert!(reason.contains(expected_failure), "{case}: {reason}");
            }
            assert_none_failed_but(&report, &cases);
        } else {
            for case in cases {
                assert_passed(&report, case);
            }
            assert_none_failed_but(&report, &[]);
        }
    }
}

#[tokio::test]
async fn restart_resumes_drained_call_rejects_sealing_after_drain() {
    let report = run(&declaring(
        Capability::InterruptReason,
        Defects {
            interrupt_after_draining: true,
            ..Defects::default()
        },
    ))
    .await;
    let name = "restart_resumes_drained_call";
    let reason = failed(&report, name);
    assert!(
        reason.contains("must continue to its scripted completion"),
        "{reason}"
    );
    assert_passed(&report, "interrupt_reason_shutdown_durable");
    assert_none_failed_but(&report, &[name]);
}

fn command_subject(defect: Option<&'static str>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        user_command: defect,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::UserCommands);
    subject
}

#[tokio::test]
async fn user_commands_keep_replies_out_of_history() {
    let report = run(&command_subject(None)).await;
    for case in CASES
        .iter()
        .filter(|case| case.name.starts_with("user_commands_"))
    {
        assert_passed(&report, case.name);
    }
}

#[tokio::test]
async fn user_command_faults_fail_by_name() {
    for (defect, case) in [
        ("history", "user_commands_history_isolation"),
        ("duplicate", "user_commands_forward_once"),
        ("no_person", "user_commands_no_person"),
        ("collision", "user_commands_collision"),
        ("progress", "user_commands_progress_order"),
        ("unsafe_host", "user_commands_unsafe_host_menu"),
        ("owner", "user_commands_owner_only"),
    ] {
        failed(&run(&command_subject(Some(defect))).await.suite, case);
    }
}

#[tokio::test]
async fn user_command_outcome_unknown_passes_without_a_menu() {
    let mut subject = command_subject(None);
    subject.no_user_command_menu = true;
    let report = run(&subject).await;
    assert_eq!(
        report.outcome("user_commands_outcome_unknown"),
        Some(&CaseOutcome::Passed)
    );
}

#[tokio::test]
async fn user_command_outcome_unknown_rejects_wrong_provider_key_without_a_menu() {
    let mut subject = command_subject(Some("wrong_forwarded_key"));
    subject.no_user_command_menu = true;
    let report = run(&subject).await;
    let reason = failed(&report, "user_commands_outcome_unknown");
    assert!(
        reason.starts_with("the lost-reply invocation must reach the provider exactly once:")
            && reason.contains("wrong-forwarded-call-key"),
        "{reason}"
    );
}

#[tokio::test]
async fn user_command_crash_faults_fail_by_name() {
    for defect in ["retry_after_crash", "report_failed"] {
        failed(
            &run(&command_subject(Some(defect))).await.suite,
            "user_commands_outcome_unknown",
        );
    }
}

#[tokio::test]
async fn user_command_cutoff_defect_fails_after_forward_by_name() {
    let report = run(&command_subject(Some("cutoff_failed"))).await;
    let reason = failed(&report, "user_commands_cutoff_after_forward");
    assert!(reason.contains("outcome_unknown"), "{reason}");
    assert_passed(&report, "user_commands_cutoff_before_forward");
}

/// The pairing case's call carries arguments over the inline limit with
/// top-level `id` and `name` members, which a descriptors read replaces
/// with an `args_ref`; a faithful runner keeps every pairing field and
/// passes.
#[tokio::test]
async fn described_arguments_with_id_and_name_keep_their_pairing() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.descriptor_fixtures = true;
    subject.descriptor_case = Some("media_descriptors_pairing");
    let report = run(&subject).await;
    assert_passed(&report, "media_descriptors_pairing");
}

#[tokio::test]
async fn descriptor_provider_rows_accept_a_faithful_opaque_key_runner() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.descriptor_fixtures = true;
    subject.descriptor_case = Some("media_descriptors_provider_rows");
    let report = run(&subject).await;
    assert_passed(&report, "media_descriptors_provider_rows");
}

#[tokio::test]
async fn descriptor_provider_rows_reject_an_omitted_untagged_tool_call_tag_row() {
    let mut subject = FakeSubject::new(Defects {
        media: Some("missing_tag_row"),
        ..Defects::default()
    });
    subject.descriptor_fixtures = true;
    subject.descriptor_case = Some("media_descriptors_provider_rows");
    let report = run(&subject).await;
    let reason = failed(&report, "media_descriptors_provider_rows");
    assert!(reason.contains("part_digests row count"), "{reason}");
    let failures = report
        .cases
        .iter()
        .filter(|case| matches!(case.outcome, CaseOutcome::Failed { .. }))
        .map(|case| case.case)
        .collect::<Vec<_>>();
    assert_eq!(failures, ["media_descriptors_provider_rows"]);
}

#[tokio::test]
async fn descriptor_part_order_fault_fails_runner_check_by_name() {
    let mut subject = FakeSubject::new(Defects {
        media: Some("part_order"),
        ..Defects::default()
    });
    subject.descriptor_fixtures = true;
    subject.descriptor_case = Some("media_descriptors_part_keys");
    let report = run(&subject).await;
    let names = [
        "media_descriptors_part_keys",
        "media_descriptors_largest_first",
    ];
    for name in names {
        assert!(
            failed(&report, name).contains("part_digests keys do not match message parts in order")
        );
    }
    assert_none_failed_but(&report, &names);
}

#[tokio::test]
async fn frame_budget_and_largest_first_pass_in_separate_cases() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.descriptor_fixtures = true;
    subject.descriptor_case = Some("media_descriptors_frame_budget");
    let report = run(&subject).await;
    assert_passed(&report, "media_descriptors_frame_budget");
    assert_passed(&report, "media_descriptors_largest_first");
}

#[tokio::test]
async fn frame_budget_context_guard_after_args_does_not_starve_largest_first() {
    let mut subject = FakeSubject::new(Defects {
        media: Some("frame_context_overflow_after_args"),
        ..Defects::default()
    });
    subject.descriptor_fixtures = true;
    subject.descriptor_case = Some("media_descriptors_frame_budget");
    let report = run(&subject).await;
    assert_passed(&report, "media_descriptors_frame_budget");
    assert_passed(&report, "media_descriptors_largest_first");
}

#[tokio::test]
async fn media_descriptors_frame_budget_only_skips_typed_context_limits() {
    let name = "media_descriptors_frame_budget";
    for (fixture, inapplicable) in [
        ("frame_context_stop", true),
        ("frame_context_overflow", true),
        ("frame_transient_context_overflow", false),
        ("frame_length_without_raw", false),
        ("frame_plain_text", false),
    ] {
        let mut subject = FakeSubject::new(Defects {
            media: Some(fixture),
            ..Defects::default()
        });
        subject.descriptor_fixtures = true;
        subject.descriptor_case = Some(name);
        subject.capabilities.insert(Capability::FinishReason);
        let report = run(&subject).await;
        assert_passed(&report, "media_descriptors_largest_first");
        if inapplicable {
            assert!(
                matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("context window")),
                "{fixture}: {:?}",
                report.outcome(name)
            );
        } else {
            assert!(
                failed(&report, name).contains("got 0 distinct"),
                "{fixture}"
            );
        }
    }
}

#[tokio::test]
async fn media_descriptors_largest_first_rejects_smallest_first_by_name() {
    let subject = FakeSubject::new(Defects {
        media: Some("smallest_first"),
        ..Defects::default()
    });
    let report = run(&subject).await;
    let name = "media_descriptors_largest_first";
    let reason = failed(&report, name);
    assert!(reason.contains("largest-first fallback"), "{reason}");
    println!("{name}: {reason}");
    assert_none_failed_but(&report, &[name]);
}

#[tokio::test]
async fn descriptor_budget_stable_passes_and_rejects_page_position_by_name() {
    let name = "media_descriptors_stable_across_pages";
    for defect in [None, Some("page_position")] {
        let mut subject = FakeSubject::new(Defects {
            media: defect,
            ..Defects::default()
        });
        subject.descriptor_fixtures = true;
        subject.descriptor_case = Some(name);
        let report = run(&subject).await;
        if defect.is_some() {
            let reason = failed(&report, name);
            assert!(reason.contains("descriptor selection changed"), "{reason}");
            println!("{name}: {reason}");
            assert_none_failed_but(&report, &[name]);
        } else {
            assert_passed(&report, name);
            assert_none_failed_but(&report, &[]);
        }
    }
}

/// The cases where a step reaches `max_steps` without the limit cutting
/// anything off.
const FINAL_STEP_CASES: &[&str] = &[
    "max_steps_final_step_completes",
    "max_steps_submit_result_completes",
];

fn final_steps(defects: Defects) -> FakeSubject {
    let mut subject = FakeSubject::new(defects);
    subject.capabilities.extend([
        Capability::MaxSteps,
        Capability::StructuredOutput,
        Capability::TurnDirectives,
    ]);
    subject
}

#[tokio::test]
async fn a_limiting_step_without_a_further_step_completes() {
    let report = run(&final_steps(Defects::default())).await;
    for name in FINAL_STEP_CASES.iter().chain(&[
        "max_steps_seals_pending_calls",
        "turn_directives_max_steps_reports_none",
    ]) {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}: {}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn ending_a_final_step_max_steps_fails_both_cases_by_name() {
    let report = run(&final_steps(Defects {
        max_steps_on_final_step: true,
        ..Defects::default()
    }))
    .await;
    for name in FINAL_STEP_CASES {
        let reason = failed(&report, name);
        assert!(
            reason.contains("must end the run completed"),
            "{name}: {reason}"
        );
        println!("NON-VACUITY BREAK {name}: {reason}");
    }
    assert_none_failed_but(&report, FINAL_STEP_CASES);
    assert_passed(&report, "max_steps_seals_pending_calls");
    assert_passed(&report, "turn_directives_max_steps_reports_none");
}

#[tokio::test]
async fn the_final_step_cases_skip_by_name_without_their_groups() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    for name in FINAL_STEP_CASES {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Skipped { missing }) if missing.contains(&Capability::MaxSteps)),
            "{name}: {:?}",
            report.outcome(name)
        );
    }
}

/// The `session_change` cases.
const SESSION_CHANGE_CASES: &[&str] = &[
    "session_refresh_applies_from_next_run",
    "session_refresh_waits_for_its_rung",
    "session_refresh_never_changes_a_running_run",
    "session_refresh_repeat_same_answer",
    "session_refresh_generation_stale_refused",
    "session_refresh_tool_outside_host_set_refused",
    "flush_prefix_applies_pending",
];

const INTERRUPT_CANCEL_CASES: &[&str] = &[
    "run_cancel_by_interrupt_now_cancelled",
    "run_cancel_by_interrupt_without_grant_refused",
    "run_cancel_by_interrupt_non_now_refused",
    "run_cancel_by_interrupt_other_session_refused",
];

const RETRACT_OWN_SEND_CASES: &[&str] = &[
    "retract_own_send_sender_retracted",
    "retract_own_send_other_sender_refused",
    "retract_own_send_shared_send_id_isolated",
];

fn sender_retracting(mut defects: Defects) -> FakeSubject {
    defects.declare_retract_own_send = true;
    let mut subject = declaring(Capability::DeliveryOrder, defects);
    subject.capabilities.insert(Capability::Retract);
    subject
}

#[tokio::test]
async fn retract_own_send_correct_runner_passes() {
    let report = run(&sender_retracting(Defects::default())).await;
    for name in RETRACT_OWN_SEND_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn retract_own_send_shared_send_id_correct_runner_passes() {
    let report = run(&sender_retracting(Defects::default())).await;
    let name = "retract_own_send_shared_send_id_isolated";
    assert_eq!(
        report.outcome(name),
        Some(&CaseOutcome::Passed),
        "{name}\n{}",
        report.render()
    );
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn retract_own_send_undeclared_is_inapplicable_and_preserves_verdict() {
    let mut subject = sender_retracting(Defects::default());
    subject.defects.declare_retract_own_send = false;
    let without = run(&subject).await;
    for name in RETRACT_OWN_SEND_CASES {
        assert_eq!(
            without.outcome(name),
            Some(&CaseOutcome::Inapplicable {
                reason: "retract_own_send is not declared".into(),
            })
        );
        assert!(without.render().contains(&format!("N/A  {name}")));
    }
    let with = run(&sender_retracting(Defects::default())).await;
    assert_eq!(without.verdict, with.verdict);
    for spec in CASES {
        if !RETRACT_OWN_SEND_CASES.contains(&spec.name) {
            assert_eq!(
                without.outcome(spec.name),
                with.outcome(spec.name),
                "{}",
                spec.name
            );
        }
    }
    assert_none_failed_but(&without, &[]);
}

async fn sender_retract_fault(defects: Defects, name: &str, reason: &str) {
    let report = run(&sender_retracting(defects)).await;
    assert!(
        failed(&report, name).contains(reason),
        "{}",
        report.render()
    );
    if defects.retract_sender_refused || defects.retract_any_non_owner {
        let shared = "retract_own_send_shared_send_id_isolated";
        assert!(
            failed(&report, shared).contains("sender A's"),
            "{}",
            report.render()
        );
        assert_none_failed_but(&report, &[name, shared]);
    } else {
        assert_none_failed_but(&report, &[name]);
    }
}

#[tokio::test]
async fn retract_own_send_refusing_sender_fails_by_name() {
    sender_retract_fault(
        Defects {
            retract_sender_refused: true,
            ..Defects::default()
        },
        "retract_own_send_sender_retracted",
        "the sender's own retract",
    )
    .await;
}

#[tokio::test]
async fn retract_own_send_admitting_any_non_owner_fails_by_name() {
    sender_retract_fault(
        Defects {
            retract_any_non_owner: true,
            ..Defects::default()
        },
        "retract_own_send_other_sender_refused",
        "another non-owner's retract",
    )
    .await;
}

#[tokio::test]
async fn retract_own_send_request_identity_fails_by_name() {
    sender_retract_fault(
        Defects {
            retract_identity_from_request: true,
            ..Defects::default()
        },
        "retract_own_send_other_sender_refused",
        "another non-owner's retract with a forged sender field",
    )
    .await;
}

#[tokio::test]
async fn retract_own_send_unqualified_lookup_fails_by_name() {
    sender_retract_fault(
        Defects {
            retract_unqualified_lookup: true,
            ..Defects::default()
        },
        "retract_own_send_shared_send_id_isolated",
        "sender A's second retract answered Retracted, not NotPending",
    )
    .await;
}

fn interrupt_cancelling(mut defects: Defects) -> FakeSubject {
    defects.declare_run_cancel_by_interrupt = true;
    declaring(Capability::DeliveryOrder, defects)
}

fn relaunching(mut defects: Defects) -> FakeSubject {
    defects.declare_refresh_relaunch = true;
    changing(defects)
}

#[tokio::test]
async fn opt_in_cancel_and_relaunch_are_inapplicable_without_declarations() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    for name in INTERRUPT_CANCEL_CASES
        .iter()
        .copied()
        .chain(["refresh_relaunch_preserves_runs_and_history"])
    {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
            "{name}: {:?}",
            report.outcome(name)
        );
        assert!(report.render().contains(&format!("N/A  {name}")));
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn run_cancel_by_interrupt_correct_runner_passes() {
    let report = run(&interrupt_cancelling(Defects::default())).await;
    for name in INTERRUPT_CANCEL_CASES {
        assert_passed(&report, name);
    }
    assert_none_failed_but(&report, &[]);
}

const STOP_ALL_CASES: &[&str] = &[
    "stop_all_after_durable_turn_end",
    "stop_all_request_id_replays",
    "stop_all_provider_failure_isolated",
    "stop_all_plan_union_only",
    "stop_all_interrupt_grant_required",
    "stop_all_holds_queued_send",
    "stop_all_turn_not_ended_is_retryable",
    "stop_all_same_request_id_at_once",
    "stop_all_provider_on_two_computers",
];

#[tokio::test]
async fn stop_all_cases_pass_a_runner_that_keeps_the_contract() {
    let report = run(&interrupt_cancelling(Defects {
        stop_all: Some("none"),
        ..Defects::default()
    }))
    .await;
    for name in STOP_ALL_CASES {
        assert_passed(&report, name);
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn stop_all_defects_fail_their_cases_by_name() {
    for (defect, cases, reason) in [
        (
            "starts_the_queued_send",
            &["stop_all_holds_queued_send"][..],
            "before the reply was stored",
        ),
        (
            "refuses_for_good",
            &["stop_all_turn_not_ended_is_retryable"],
            "stop_all_turn_not_ended",
        ),
        (
            "asks_before_the_end",
            &["stop_all_turn_not_ended_is_retryable"],
            "a provider was asked",
        ),
        (
            "asks_again",
            &[
                "stop_all_request_id_replays",
                "stop_all_same_request_id_at_once",
            ],
            "fanned out again",
        ),
        (
            "changes_the_reply",
            &[
                "stop_all_request_id_replays",
                "stop_all_same_request_id_at_once",
            ],
            "repl",
        ),
        (
            "one_entry_per_provider",
            &["stop_all_provider_on_two_computers"],
            "omitted or duplicated",
        ),
        (
            "ungranted",
            &["stop_all_interrupt_grant_required"],
            "ungranted stop-all",
        ),
    ] {
        let report = run(&interrupt_cancelling(Defects {
            stop_all: Some(defect),
            ..Defects::default()
        }))
        .await;
        for name in cases {
            assert!(
                failed(&report, name).contains(reason),
                "{defect}: {}",
                failed(&report, name)
            );
        }
        assert_none_failed_but(&report, cases);
    }
}

async fn interrupt_cancel_fault(defects: Defects, name: &str) {
    let report = run(&interrupt_cancelling(defects)).await;
    assert!(failed(&report, name).contains("was answered"));
    assert_none_failed_but(&report, &[name]);
}

#[tokio::test]
async fn run_cancel_by_interrupt_without_grant_fails_by_name() {
    interrupt_cancel_fault(
        Defects {
            cancel_sender_without_interrupt: true,
            ..Defects::default()
        },
        "run_cancel_by_interrupt_without_grant_refused",
    )
    .await;
}

#[tokio::test]
async fn run_cancel_by_interrupt_non_now_fails_by_name() {
    interrupt_cancel_fault(
        Defects {
            cancel_sender_non_now: true,
            ..Defects::default()
        },
        "run_cancel_by_interrupt_non_now_refused",
    )
    .await;
}

#[tokio::test]
async fn run_cancel_by_interrupt_other_session_fails_by_name() {
    interrupt_cancel_fault(
        Defects {
            cancel_sender_other_session: true,
            ..Defects::default()
        },
        "run_cancel_by_interrupt_other_session_refused",
    )
    .await;
}

#[tokio::test]
async fn refresh_relaunch_correct_runner_passes() {
    let report = run(&relaunching(Defects::default())).await;
    assert_passed(&report, "refresh_relaunch_preserves_runs_and_history");
    assert!(matches!(
        report.outcome("session_refresh_tool_outside_host_set_refused"),
        Some(CaseOutcome::Inapplicable { .. })
    ));
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn refresh_relaunch_mid_run_fails_by_name() {
    let report = run(&relaunching(Defects {
        refresh_applies_mid_run: true,
        ..Defects::default()
    }))
    .await;
    assert!(
        failed(&report, "refresh_relaunch_preserves_runs_and_history")
            .contains("inside a running run")
    );
    assert_none_failed_but(
        &report,
        &[
            "refresh_relaunch_preserves_runs_and_history",
            "session_refresh_never_changes_a_running_run",
        ],
    );
}

#[tokio::test]
async fn refresh_relaunch_history_rewrite_fails_by_name() {
    let report = run(&relaunching(Defects {
        relaunch_rewrites_history: true,
        ..Defects::default()
    }))
    .await;
    assert!(
        failed(&report, "refresh_relaunch_preserves_runs_and_history").contains("history bytes")
    );
    assert_none_failed_but(&report, &["refresh_relaunch_preserves_runs_and_history"]);
}

#[tokio::test]
async fn refresh_relaunch_old_tools_with_new_generation_fails_by_name() {
    let report = run(&relaunching(Defects {
        relaunch_keeps_old_tools: true,
        ..Defects::default()
    }))
    .await;
    assert!(
        failed(&report, "refresh_relaunch_preserves_runs_and_history")
            .contains("kept the old tool set")
    );
    assert_none_failed_but(
        &report,
        &[
            "refresh_relaunch_preserves_runs_and_history",
            "session_refresh_applies_from_next_run",
            "session_refresh_never_changes_a_running_run",
            "flush_prefix_applies_pending",
        ],
    );
}

fn changing(defects: Defects) -> FakeSubject {
    declaring(Capability::SessionChange, defects)
}

#[tokio::test]
async fn a_session_change_runner_passes_every_session_change_case() {
    let report = run(&changing(Defects::default())).await;
    for name in SESSION_CHANGE_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}: {}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

/// A session stating only the `immediately` rung applies every change at the
/// next run with or without a flush, so the flush case can't see the flush's
/// own effect: it still checks the next-run rule, passes, and names the rest
/// unchecked, and the case that needs a waiting rung is inapplicable by name.
#[tokio::test]
async fn a_session_stating_only_immediately_names_the_flush_effect_unchecked() {
    let report = run(&changing(Defects {
        states_only_immediately: true,
        ..Defects::default()
    }))
    .await;
    assert!(
        matches!(
            report.outcome("flush_prefix_applies_pending"),
            Some(CaseOutcome::PassedWithInapplicableRule { reason })
                if reason.contains("only the immediately rung")
        ),
        "{}",
        report.render()
    );
    assert!(
        matches!(
            report.outcome("session_refresh_waits_for_its_rung"),
            Some(CaseOutcome::Inapplicable { .. })
        ),
        "{}",
        report.render()
    );
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn session_change_cases_skip_by_name_without_the_group() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    for name in SESSION_CHANGE_CASES {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Skipped { missing }) if missing.contains(&Capability::SessionChange)),
            "{name}: {:?}",
            report.outcome(name)
        );
        assert!(report.render().contains(&format!("SKIP {name}")));
    }
}

/// Each faulty runner fails exactly the named cases, each with a reason
/// holding `message`, and passes every other session_change case.
async fn session_change_break(defects: Defects, expected: &[&str], message: &str) {
    let report = run(&changing(defects)).await;
    for name in expected {
        let reason = failed(&report, name);
        assert!(reason.contains(message), "{name}: {reason}");
        println!("NON-VACUITY BREAK {name}: {reason}");
    }
    assert_none_failed_but(&report, expected);
    for name in SESSION_CHANGE_CASES {
        if !expected.contains(name) {
            assert_passed(&report, name);
        }
    }
}

#[tokio::test]
async fn a_refresh_applied_inside_a_running_run_fails_the_next_run_rule() {
    session_change_break(
        Defects {
            refresh_applies_mid_run: true,
            ..Defects::default()
        },
        &["session_refresh_never_changes_a_running_run"],
        "the change applied inside a running run",
    )
    .await;
}

#[tokio::test]
async fn a_flush_applied_inside_a_running_run_fails_the_flush_case() {
    session_change_break(
        Defects {
            flush_applies_mid_run: true,
            ..Defects::default()
        },
        &["flush_prefix_applies_pending"],
        "the change applied inside a running run",
    )
    .await;
}

#[tokio::test]
async fn a_flush_that_never_applies_fails_the_flush_case() {
    session_change_break(
        Defects {
            flush_ignored: true,
            ..Defects::default()
        },
        &["flush_prefix_applies_pending"],
        "not the new plan's tools",
    )
    .await;
}

#[tokio::test]
async fn hiding_the_running_run_fails_the_held_cases() {
    session_change_break(
        Defects {
            refresh_hides_running_run: true,
            ..Defects::default()
        },
        &[
            "session_refresh_never_changes_a_running_run",
            "flush_prefix_applies_pending",
        ],
        "run_in_progress: false",
    )
    .await;
}

#[tokio::test]
async fn claiming_the_next_run_for_a_waiting_rung_fails_the_rung_case() {
    session_change_break(
        Defects {
            refresh_claims_next_run: true,
            ..Defects::default()
        },
        &["session_refresh_waits_for_its_rung"],
        "applies_from_next_run: true",
    )
    .await;
}

#[tokio::test]
async fn an_immediately_rung_that_waits_fails_the_next_run_cases() {
    session_change_break(
        Defects {
            immediately_waits_for_rebuild: true,
            ..Defects::default()
        },
        &[
            "session_refresh_applies_from_next_run",
            "session_refresh_never_changes_a_running_run",
        ],
        "offered",
    )
    .await;
}

#[tokio::test]
async fn refusing_an_identical_repeat_fails_the_repeat_case() {
    session_change_break(
        Defects {
            refresh_repeat_refused: true,
            ..Defects::default()
        },
        &["session_refresh_repeat_same_answer"],
        "generation_stale",
    )
    .await;
}

#[tokio::test]
async fn accepting_a_stale_generation_fails_the_stale_case() {
    session_change_break(
        Defects {
            refresh_stale_accepted: true,
            ..Defects::default()
        },
        &["session_refresh_generation_stale_refused"],
        "not refused",
    )
    .await;
}

#[tokio::test]
async fn a_host_set_checked_by_name_only_fails_the_host_set_case() {
    session_change_break(
        Defects {
            host_set_by_name_only: true,
            ..Defects::default()
        },
        &["session_refresh_tool_outside_host_set_refused"],
        "a kept name with a changed definition",
    )
    .await;
}

/// The `host_history` cases.
const HISTORY_CASES: &[&str] = &[
    "history_pages_back_to_the_first_message",
    "history_mid_matches_read",
    "history_never_serves_a_reverted_branch",
    "history_cursor_expired_after_a_revert_past_it",
    "history_boundary_order",
    "history_before_mid_reaches_host_prefix",
    "history_version_rises_at_a_revert",
    "history_from_ordinal_and_before_ordinal",
    "history_unknown_ordinal_refused",
    "history_before_ordinal_reaches_host_prefix",
];

/// A fake that declares `host_history` and can seed host history; with
/// `prefix`, every session also holds that many host entries before the
/// runner's first numbered message.
fn history_subject(defect: LineageDefect, prefix: u64) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        lineage: defect,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::HostHistory);
    subject.host_prefix_hook = true;
    subject.host_prefix_everywhere = prefix;
    subject
}

#[tokio::test]
async fn history_cursor_expires_with_a_numbered_system_prefix() {
    let mut subject = FakeSubject::new(Defects {
        system_prefix_row: true,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::HostHistory);
    let report = run(&subject).await;
    assert_passed(&report, "history_cursor_expired_after_a_revert_past_it");
}

/// Without the hooks a history case needs, it is inapplicable by name,
/// never passed.
#[tokio::test]
async fn history_cases_without_their_hooks_are_inapplicable() {
    let mut subject = history_subject(LineageDefect::None, 0);
    subject.host_prefix_hook = false;
    let report = run(&subject).await;
    for name in [
        "history_boundary_order",
        "history_before_mid_reaches_host_prefix",
    ] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("host history")),
            "{name}: {:?}",
            report.outcome(name)
        );
    }
    assert!(matches!(
        report.outcome(COST_CASE),
        Some(CaseOutcome::Inapplicable { reason }) if reason.contains("cannot seed")
    ));
}

/// `defect` fails `case` by name. Other failures are allowed only among
/// `family`, the cases sharing the broken fixture; every case outside it
/// passes.
async fn lineage_break(subject: FakeSubject, case: &str, family: &[&str]) -> String {
    let report = run(&subject).await;
    let reason = failed(&report, case);
    for outcome in &report.cases {
        if matches!(outcome.outcome, CaseOutcome::Failed { .. }) {
            assert!(
                family.contains(&outcome.case),
                "{} also failed\n{}",
                outcome.case,
                report.render()
            );
        }
    }
    let outside: Vec<&str> = CASES
        .iter()
        .map(|spec| spec.name)
        .filter(|name| !family.contains(name))
        .collect();
    for name in outside {
        assert_passed(&report, name);
    }
    reason
}

fn family() -> Vec<&'static str> {
    HISTORY_CASES.to_vec()
}

#[tokio::test]
async fn an_older_cursor_skipping_a_page_fails_the_paging_case() {
    lineage_break(
        history_subject(LineageDefect::HistoryOlderSkipsPage, 0),
        "history_pages_back_to_the_first_message",
        HISTORY_CASES,
    )
    .await;
}

#[tokio::test]
async fn history_minting_its_own_ids_fails_the_mid_case() {
    let reason = lineage_break(
        history_subject(LineageDefect::HistoryMintsOwnIds, 0),
        "history_mid_matches_read",
        HISTORY_CASES,
    )
    .await;
    assert!(reason.contains("never serves under that mid"), "{reason}");
}

#[tokio::test]
async fn window_entries_served_from_the_host_fail_the_mid_case() {
    let reason = lineage_break(
        history_subject(LineageDefect::HistoryWindowFromHost, 0),
        "history_mid_matches_read",
        HISTORY_CASES,
    )
    .await;
    assert!(reason.contains("served differently"), "{reason}");
}

#[tokio::test]
async fn history_serving_a_reverted_branch_fails_the_revert_case() {
    lineage_break(
        history_subject(LineageDefect::HistoryServesRevertedBranch, 0),
        "history_never_serves_a_reverted_branch",
        HISTORY_CASES,
    )
    .await;
}

#[tokio::test]
async fn an_expired_cursor_answered_empty_fails_the_expiry_case() {
    let reason = lineage_break(
        history_subject(LineageDefect::HistoryExpiredAsEmptyPage, 0),
        "history_cursor_expired_after_a_revert_past_it",
        HISTORY_CASES,
    )
    .await;
    assert!(reason.contains("not refused"), "{reason}");
}

#[tokio::test]
async fn a_host_prefix_after_the_numbered_entries_fails_the_boundary_case() {
    lineage_break(
        history_subject(LineageDefect::HistoryPrefixAfterNumbered, 0),
        "history_boundary_order",
        HISTORY_CASES,
    )
    .await;
}

#[tokio::test]
async fn before_mid_answered_empty_fails_the_below_window_case() {
    let reason = lineage_break(
        history_subject(LineageDefect::HistoryBeforeMidEmpty, 0),
        "history_before_mid_reaches_host_prefix",
        HISTORY_CASES,
    )
    .await;
    assert!(reason.contains("omitted the host prefix"), "{reason}");
}

/// The cost case passes a runner whose step work does not grow with the
/// seeded history, and fails one whose every step walks it.
#[tokio::test]
async fn per_step_cost_passes_a_flat_runner_and_fails_one_that_walks_history() {
    let mut flat = FakeSubject::new(Defects::default());
    flat.seed_hook = true;
    let report = run(&flat).await;
    assert_eq!(
        report.outcome(COST_CASE),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    let mut walking = FakeSubject::new(Defects {
        lineage: LineageDefect::CostWalksHistory,
        ..Defects::default()
    });
    walking.seed_hook = true;
    let reason = lineage_break(walking, COST_CASE, &[COST_CASE]).await;
    assert!(reason.contains("ratio"), "{reason}");
}

#[tokio::test]
async fn a_history_version_kept_at_a_revert_fails_the_revert_version_case() {
    let reason = lineage_break(
        history_subject(LineageDefect::HistoryVersionStaticAtRevert, 0),
        "history_version_rises_at_a_revert",
        &family(),
    )
    .await;
    assert!(reason.contains("left history_version"), "{reason}");
}

#[tokio::test]
async fn an_ordinal_seek_off_by_one_fails_the_seek_case() {
    let reason = lineage_break(
        history_subject(LineageDefect::HistoryOrdinalSeekOffByOne, 0),
        "history_from_ordinal_and_before_ordinal",
        &family(),
    )
    .await;
    assert!(reason.contains("from_ordinal 3 served"), "{reason}");
}

#[tokio::test]
async fn an_unknown_ordinal_answered_empty_fails_the_unknown_ordinal_case() {
    let reason = lineage_break(
        history_subject(LineageDefect::HistoryUnknownOrdinalEmpty, 0),
        "history_unknown_ordinal_refused",
        &family(),
    )
    .await;
    assert!(reason.contains("not refused"), "{reason}");
}

#[tokio::test]
async fn before_the_lowest_ordinal_answered_empty_fails_the_unnumbered_case() {
    let reason = lineage_break(
        history_subject(LineageDefect::HistoryBeforeLowestOrdinalEmpty, 0),
        "history_before_ordinal_reaches_host_prefix",
        &family(),
    )
    .await;
    assert!(reason.contains("newest counted host prefix"), "{reason}");
}

/// The display, client-message-id and live-event cases.
const DISPLAY_AND_LIVE_CASES: &[&str] = &[
    "display_own_run_records_model",
    "display_row_is_the_profile_projection",
    "display_limits_cut_on_a_utf8_boundary",
    "display_without_limits_is_whole",
    "display_pages_carry_finished_messages_only",
    "client_message_id_on_display_rows_never_in_read",
    "client_message_id_resend_with_another_id_refused",
    "live_message_and_tool_events_durable",
    "live_run_events",
    "live_attach_replays_the_current_step",
    "live_attach_replays_step_controls",
    "live_attach_idle_unchanged",
    "live_seq_rises_across_lanes",
    "live_untimed_history_call_leaves_times_out",
];

const LIVE_IDS_CASES: &[&str] = &[
    "live_ids_rekey_on_store",
    "live_ids_not_sent_without_opt_in",
    "live_ids_never_stored_resets",
];

const BLOCK_ORDER_CASES: &[&str] = &[
    "block_order_announcements",
    "block_order_storage",
    "block_order_reset_and_attach",
];

async fn block_order_report(defect: Option<fake::block_order::Defect>) -> FakeReport {
    block_order_report_with(Defects {
        block_order: defect,
        ..Defects::default()
    })
    .await
}

async fn block_order_report_with(defects: Defects) -> FakeReport {
    let mut subject = FakeSubject::new(defects);
    subject.capabilities = [
        Capability::BlockOrder,
        Capability::LiveEvents,
        Capability::ReadDisplayFacts,
    ]
    .into();
    subject.kill_points.clear();
    run(&subject).await
}

#[tokio::test]
async fn block_order_correct_runner_passes_all_three_cases() {
    let report = block_order_report(None).await;
    for name in BLOCK_ORDER_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}: {}",
            report.render()
        );
    }
}

#[test]
fn block_order_storage_accepts_projected_inline_tool_result() {
    use cortexkit_role_llm_runner::display::{opencode_v2, DisplayEntry, DisplayPart};
    use cortexkit_role_llm_runner_conformance::block_order::{check_storage, StoredMessage};
    use serde_json::json;

    let body = json!({
        "type":"assistant",
        "content":[{"type":"tool","id":"call-1","name":"echo","state":{
            "status":"completed","input":{},"content":[
                {"type":"text","text":"answer"},
                {"type":"file","mime":"text/plain","uri":"https://example.test/output.txt"}
            ]
        }}]
    });
    let row = opencode_v2(&body, None).unwrap();
    let [DisplayPart::ToolCall(call), DisplayPart::ToolResult(result)] = row.parts.as_slice()
    else {
        panic!("expected a call and inline result, got {:?}", row.parts);
    };
    assert_eq!(call.part, result.part);
    assert_eq!(result.files.len(), 1);

    let stored = StoredMessage::new(
        serde_json::from_value(json!({
            "ordinal":1,"mid":"m1","message":body,"role":"assistant",
            "part_orders":[{"part":"0","order":0}]
        }))
        .unwrap(),
        DisplayEntry::new(1, "m1", 10, row),
        vec!["0".into()],
    );
    let recording = [
        json!({"kind":"control","seq":1,"cursor":{"wal_seq":1,"sub_index":0},
            "event":{"type":"message_started","mid":"m1"}}),
        json!({"kind":"display","seq":2,"event":{
            "type":"block_started","mid":"m1","order":0,"kind":"tool_call",
            "tool_call_id":"call-1","name":"echo"}}),
        json!({"kind":"control","seq":3,"cursor":{"wal_seq":2,"sub_index":0},
            "event":{"type":"message_finished","mid":"m1"}}),
    ];
    check_storage(&recording, &stored).unwrap();
}

#[tokio::test]
async fn block_order_declared_no_stored_resets_reports_only_that_leg_inapplicable() {
    let report = block_order_report_with(Defects {
        block_order_declares_no_stored_resets: true,
        block_order_omits_stored_reset: true,
        ..Defects::default()
    })
    .await;
    assert_eq!(
        report.outcome("block_order_announcements"),
        Some(&CaseOutcome::Passed)
    );
    assert_eq!(
        report.outcome("block_order_storage"),
        Some(&CaseOutcome::Passed)
    );
    let reason = "rule 8: stored-reset leg: the adapter declares that the runner never resets a stored message";
    assert_eq!(
        report.outcome("block_order_reset_and_attach"),
        Some(&CaseOutcome::PassedWithInapplicableRule {
            reason: reason.into()
        })
    );
    let rendered = report.render();
    assert!(rendered.lines().any(|line| line
        == format!(
            "PASS block_order_reset_and_attach (one rule not applicable by declaration: {reason})"
        )));
}

#[tokio::test]
async fn block_order_declared_no_stored_resets_still_checks_unstored_reset_and_attach() {
    use fake::block_order::Defect as D;

    for (defect, error) in [
        (
            D::RenumberingReset,
            "display_reset did not withdraw the ordered message's earlier words",
        ),
        (
            D::MissingAttachAnnouncement,
            "attach snapshot changed or omitted earlier announcements",
        ),
        (
            D::StoredResetDroppedBlock,
            "snapshot did not announce exactly the stored orders",
        ),
    ] {
        let report = block_order_report_with(Defects {
            block_order: Some(defect),
            block_order_declares_no_stored_resets: true,
            block_order_omits_stored_reset: true,
            ..Defects::default()
        })
        .await;
        assert_eq!(
            failed(&report, "block_order_reset_and_attach"),
            format!("rule 8: {error}")
        );
    }
}

#[tokio::test]
async fn block_order_stored_reset_evidence_must_match_the_declaration() {
    for (declares_no_stored_resets, omits_stored_reset, error) in [
        (false, true, "rule 8: no stored reset snapshot was recorded"),
        (true, false, "rule 8: recorded a stored reset despite the adapter declaring that the runner never resets a stored message"),
    ] {
        let report = block_order_report_with(Defects {
            block_order_declares_no_stored_resets: declares_no_stored_resets,
            block_order_omits_stored_reset: omits_stored_reset,
            ..Defects::default()
        })
        .await;
        assert_eq!(failed(&report, "block_order_reset_and_attach"), error);
    }
}

#[tokio::test]
async fn block_order_declared_no_unstored_resets_reports_only_that_leg_inapplicable() {
    let report = block_order_report_with(Defects {
        block_order_declares_no_unstored_resets: true,
        block_order_omits_unstored_reset: true,
        ..Defects::default()
    })
    .await;
    assert_eq!(
        report.outcome("block_order_reset_and_attach"),
        Some(&CaseOutcome::PassedWithInapplicableRule {
            reason: "rule 8: unstored-reset leg: the adapter declares that the runner never resets an unstored message".into(),
        })
    );
}

#[tokio::test]
async fn block_order_declared_no_resets_of_either_kind_names_both_legs() {
    let report = block_order_report_with(Defects {
        block_order_declares_no_unstored_resets: true,
        block_order_omits_unstored_reset: true,
        block_order_declares_no_stored_resets: true,
        block_order_omits_stored_reset: true,
        ..Defects::default()
    })
    .await;
    let Some(CaseOutcome::PassedWithInapplicableRule { reason }) =
        report.outcome("block_order_reset_and_attach")
    else {
        panic!("{}", report.render());
    };
    assert!(
        reason.contains("unstored-reset leg") && reason.contains("; rule 8: stored-reset leg"),
        "{reason}"
    );
}

#[tokio::test]
async fn block_order_unstored_reset_evidence_must_match_the_declaration() {
    for (declares_no_unstored_resets, omits_unstored_reset, error) in [
        (false, true, "rule 8: no unstored reset snapshot was recorded"),
        (true, false, "rule 8: recorded an unstored reset despite the adapter declaring that the runner never resets an unstored message"),
    ] {
        let report = block_order_report_with(Defects {
            block_order_declares_no_unstored_resets: declares_no_unstored_resets,
            block_order_omits_unstored_reset: omits_unstored_reset,
            ..Defects::default()
        })
        .await;
        assert_eq!(failed(&report, "block_order_reset_and_attach"), error);
    }
}

#[tokio::test]
async fn block_order_attach_snapshot_names_an_event_that_is_not_an_announcement_or_delta() {
    let report = block_order_report_with(Defects {
        block_order: Some(fake::block_order::Defect::ControlAfterAttachReset),
        ..Defects::default()
    })
    .await;
    assert_eq!(
        failed(&report, "block_order_reset_and_attach"),
        "rule 8: snapshot contained something other than an announcement or delta: tool_started on the control lane after display_reset"
    );
}

#[tokio::test]
async fn block_order_cases_are_inapplicable_without_the_group() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities = [Capability::LiveEvents, Capability::ReadDisplayFacts].into();
    subject.kill_points.clear();
    let report = run(&subject).await;
    for name in BLOCK_ORDER_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Inapplicable {
                reason: "block_order is not declared".into(),
            }),
            "{name}: {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn block_order_bad_announcements_and_deltas_fail_by_name() {
    use fake::block_order::Defect as D;

    for (defect, error) in [
        (D::SkipOrder, "rule 5: announcement order"),
        (D::RepeatOrder, "rule 5: announcement order"),
        (D::DeltaBeforeAnnouncement, "delta before announcement"),
        (D::DeltaWithNoOrder, "ordered and unordered deltas mixed"),
        (
            D::AnnounceAfterUnorderedDelta,
            "block_started mixed with unordered deltas",
        ),
        (
            D::ToolBeforeAnnouncement,
            "rule 6: live tool_started before announcement",
        ),
        (
            D::UnorderedToolBeforeAnnouncement,
            "rule 6: live tool_started preceded the ordered message's announcements without an order",
        ),
    ] {
        let report = block_order_report(Some(defect)).await;
        let why = failed(&report, "block_order_announcements");
        assert!(why.contains(error), "{defect:?}: {why}");
    }
}

#[tokio::test]
async fn block_order_bad_storage_join_fails_by_name() {
    use fake::block_order::Defect as D;

    for (defect, error) in [
        (
            D::UnannouncedStoredOrder,
            "stored order 3 was not announced before message_finished",
        ),
        (D::StoredKind, "different kind in the display row"),
        (D::StoredOrderReversed, "strictly ascending orders"),
        (
            D::WrongAnnouncedToolName,
            "different tool_call_id or name in the display row",
        ),
        (
            D::DuplicateStoredText,
            r#"the display row repeats stored part key "text" with text after text"#,
        ),
        (
            D::TopLevelInlineFile,
            r#"the display row repeats stored part key "tool" with file after tool_call"#,
        ),
        (
            D::WrongInlineResultCallId,
            r#"inline tool result for stored part "tool" has tool_call_id "call-2", expected "call-1""#,
        ),
    ] {
        let report = block_order_report(Some(defect)).await;
        let why = failed(&report, "block_order_storage");
        assert!(
            why.starts_with("rule 7:") && why.contains(error),
            "{defect:?}: {why}"
        );
    }
}

#[tokio::test]
async fn block_order_bad_reset_or_attach_fails_by_name() {
    use fake::block_order::Defect as D;

    for (defect, error) in [
        (
            D::LateAttachAnnouncement,
            "delta before all block announcements",
        ),
        (
            D::MissingAttachAnnouncement,
            "attach snapshot changed or omitted earlier announcements",
        ),
        (
            D::StoredResetDroppedBlock,
            "did not announce exactly the stored orders",
        ),
        (
            D::StoredResetChangedKind,
            "different kind in the display row",
        ),
        (
            D::StoredResetWrongDelta,
            "used a stored order for the wrong part's delta",
        ),
        (
            D::RenumberingReset,
            "display_reset did not withdraw the ordered message's earlier words",
        ),
    ] {
        let report = block_order_report(Some(defect)).await;
        let why = failed(&report, "block_order_reset_and_attach");
        assert!(
            why.starts_with("rule 8:") && why.contains(error),
            "{defect:?}: {why}"
        );
    }
}

#[test]
fn block_order_recorded_rekey_and_cursor_replay_keep_message_state() {
    use cortexkit_role_llm_runner_conformance::block_order::check_announcement_order;
    use serde_json::json;

    let recording = [
        json!({"kind":"control","event":{"type":"tool_started","mid":"earlier","order":5,"tool_call_id":"previous","name":"echo","arguments":"{}"}}),
        json!({"kind":"display","event":{"type":"block_started","live_id":"live-2","order":0,"kind":"text"}}),
        json!({"kind":"control","event":{"type":"message_started","mid":"m2","live_id":"live-2"}}),
        json!({"kind":"display","event":{"type":"text_delta","mid":"m2","part":"p2","delta":"second","order":0}}),
    ];
    check_announcement_order(&recording, 1).unwrap();
    assert!(check_announcement_order(&recording, 0)
        .unwrap_err()
        .contains("live tool_started before announcement"));
}

async fn live_ids_report(defects: Defects) -> FakeReport {
    let mut subject = FakeSubject::new(defects);
    subject.capabilities = [Capability::LiveEvents, Capability::LiveIds].into();
    subject.kill_points.clear();
    run(&subject).await
}

#[tokio::test]
async fn live_ids_correct_runner_passes_all_three_cases() {
    let report = live_ids_report(Defects::default()).await;
    for name in LIVE_IDS_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}: {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn live_ids_tool_input_name_on_continuation_fails_by_name() {
    for wire_name in [r#""conformance_echo""#, "null"] {
        let report = live_ids_report(Defects {
            tool_input_name_json_on_continuation: Some(wire_name),
            ..Defects::default()
        })
        .await;
        let failure = failed(&report, "live_ids_rekey_on_store");
        assert!(
            failure.contains("tool_input_delta carries tool_name on a non-first chunk"),
            "tool_name {wire_name}: {failure}"
        );
        for name in [
            "live_ids_not_sent_without_opt_in",
            "live_ids_never_stored_resets",
        ] {
            assert_eq!(report.outcome(name), Some(&CaseOutcome::Passed));
        }
    }
}

#[tokio::test]
async fn live_ids_storage_only_at_message_end_passes_all_three_cases() {
    let report = live_ids_report(Defects {
        live_ids_store_at_end: true,
        ..Defects::default()
    })
    .await;
    for name in LIVE_IDS_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}: {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn live_ids_without_opt_in_fails_by_name() {
    let report = live_ids_report(Defects {
        live_ids_without_opt_in: true,
        ..Defects::default()
    })
    .await;
    assert!(
        failed(&report, "live_ids_not_sent_without_opt_in").contains("without subscriber opt-in")
    );
    for name in ["live_ids_rekey_on_store", "live_ids_never_stored_resets"] {
        assert_eq!(report.outcome(name), Some(&CaseOutcome::Passed));
    }
}

#[tokio::test]
async fn live_ids_control_before_storage_fails_by_name() {
    let report = live_ids_report(Defects {
        live_ids_started_before_storage: true,
        ..Defects::default()
    })
    .await;
    for name in LIVE_IDS_CASES {
        assert!(failed(&report, name).contains("control event was sent before native storage"));
    }
}

#[tokio::test]
async fn live_ids_different_rekey_id_fails_by_name() {
    let report = live_ids_report(Defects {
        live_ids_rekey_mismatch: true,
        ..Defects::default()
    })
    .await;
    assert!(failed(&report, "live_ids_rekey_on_store").contains("same live_id"));
    for name in [
        "live_ids_not_sent_without_opt_in",
        "live_ids_never_stored_resets",
    ] {
        assert_eq!(report.outcome(name), Some(&CaseOutcome::Passed));
    }
}

#[tokio::test]
async fn live_ids_delta_after_storage_fails_by_name() {
    let report = live_ids_report(Defects {
        live_ids_after_storage: true,
        ..Defects::default()
    })
    .await;
    assert!(failed(&report, "live_ids_rekey_on_store").contains("never live_id"));
}

#[tokio::test]
async fn live_ids_missing_abort_reset_fails_by_name() {
    let report = live_ids_report(Defects {
        live_ids_no_reset: true,
        ..Defects::default()
    })
    .await;
    assert!(
        failed(&report, "live_ids_never_stored_resets").contains("did not end with display_reset")
    );
}

#[tokio::test]
async fn live_ids_missing_adapter_hook_is_inapplicable_by_name() {
    let report = live_ids_report(Defects {
        live_ids_no_fixture: true,
        ..Defects::default()
    })
    .await;
    for name in LIVE_IDS_CASES {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("live_ids_observation")),
            "{name}: {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn live_ids_missing_groups_are_inapplicable_by_name() {
    for missing in [Capability::LiveIds, Capability::LiveEvents] {
        let mut subject = FakeSubject::new(Defects::default());
        subject.capabilities = [Capability::LiveEvents, Capability::LiveIds].into();
        subject.capabilities.remove(&missing);
        subject.kill_points.clear();
        let report = run(&subject).await;
        for name in LIVE_IDS_CASES {
            assert!(
                matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason.contains(&missing.name())),
                "{name}: {}",
                report.render()
            );
        }
    }
}

/// A fake declaring the display, client-message-id and live-event groups.
fn displaying(defects: Defects) -> FakeSubject {
    let host = defects.display_host.is_some()
        || defects.model_fallback.is_some()
        || defects.reply_model.is_some();
    let mut subject = FakeSubject::new(defects);
    subject.capabilities.extend([
        Capability::HostHistory,
        Capability::HistoryDisplay,
        Capability::LiveEvents,
        Capability::ClientMessageId,
        Capability::RunCause,
    ]);
    if host {
        subject.capabilities.insert(Capability::ReadDisplayFacts);
    }
    subject
}

/// Each of `failing` failed, with a reason holding `says`, and every other
/// display, live-event and `cache_ttl` case passed.
fn fails_only(report: &SuiteReport, failing: &[&str], says: &str) {
    for case in DISPLAY_AND_LIVE_CASES {
        if failing.contains(case) {
            let reason = failed(report, case);
            assert!(reason.contains(says), "{case}: {reason}");
        } else {
            assert_eq!(
                report.outcome(case),
                Some(&CaseOutcome::Passed),
                "{case}\n{}",
                report.render()
            );
        }
    }
}

#[tokio::test]
async fn a_faithful_runner_passes_the_display_live_and_cache_ttl_cases() {
    fails_only(&run(&displaying(Defects::default())).await.suite, &[], "");
}

#[tokio::test]
async fn host_parts_display_projection_accepts_explicit_user_marks() {
    let report = run(&displaying(Defects {
        display_host: Some("user"),
        ..Defects::default()
    }))
    .await;
    assert_eq!(
        report.outcome("display_row_is_the_profile_projection"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn host_code_projection_strips_code_with_host() {
    let report = run(&displaying(Defects {
        display_host: Some("code"),
        ..Defects::default()
    }))
    .await;
    assert_eq!(
        report.outcome("display_row_is_the_profile_projection"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    assert_eq!(
        report.outcome("host_parts_agree_with_display_rows"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn host_code_without_host_fails_projection_by_name() {
    let report = run(&displaying(Defects {
        display_host: Some("code_without_host"),
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, "display_row_is_the_profile_projection")
        .contains("host_code requires host: true"));
}

#[tokio::test]
async fn host_code_on_system_fails_projection_by_name() {
    let report = run(&displaying(Defects {
        display_host: Some("code_non_user"),
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, "display_row_is_the_profile_projection")
        .contains("host must be emitted only as true on a user, assistant or synthetic part"));
}

#[tokio::test]
async fn host_parts_mismatched_forms_fail_agreement_by_name() {
    for mode in [
        "missing_read_fact",
        "read_only",
        "code_mismatch",
        "stray_read_key",
        "non_user_read_fact",
    ] {
        let report = run(&displaying(Defects {
            display_host: Some(mode),
            ..Defects::default()
        }))
        .await;
        assert!(
            failed(&report, "host_parts_agree_with_display_rows").contains("host_parts"),
            "{mode}"
        );
    }
}

#[tokio::test]
async fn host_parts_agreement_needs_no_shared_profile() {
    for mode in ["user", "assistant", "code"] {
        let report = run(&displaying(Defects {
            display_host: Some(mode),
            display_no_profile: true,
            ..Defects::default()
        }))
        .await;
        assert_eq!(
            report.outcome("host_parts_agree_with_display_rows"),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
        assert!(matches!(
            report.outcome("display_row_is_the_profile_projection"),
            Some(CaseOutcome::Inapplicable { .. })
        ));
    }
    let report = run(&displaying(Defects {
        display_host: Some("missing_read_fact"),
        display_no_profile: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, "host_parts_agree_with_display_rows").contains("host_parts"));
}

#[tokio::test]
async fn host_parts_agreement_is_inapplicable_without_host_forms_or_counterpart() {
    let mut subject = displaying(Defects::default());
    subject.capabilities.insert(Capability::ReadDisplayFacts);
    let report = run(&subject).await;
    assert!(
        matches!(report.outcome("host_parts_agree_with_display_rows"),
        Some(CaseOutcome::Inapplicable { reason }) if reason.contains("neither form"))
    );
    subject.capabilities.remove(&Capability::HistoryDisplay);
    subject.defects.display_host = Some("user");
    let report = run(&subject).await;
    assert!(matches!(
        report.outcome("host_parts_agree_with_display_rows"),
        Some(CaseOutcome::Inapplicable { .. })
    ));
    let mut subject = displaying(Defects {
        display_host: Some("code"),
        ..Defects::default()
    });
    subject.capabilities.remove(&Capability::ReadDisplayFacts);
    let report = run(&subject).await;
    assert!(matches!(
        report.outcome("host_parts_agree_with_display_rows"),
        Some(CaseOutcome::Inapplicable { .. })
    ));
    assert_eq!(
        report.outcome("display_row_is_the_profile_projection"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    let mut subject = displaying(Defects {
        display_host: Some("code"),
        ..Defects::default()
    });
    subject.capabilities.remove(&Capability::HostHistory);
    let report = run(&subject).await;
    assert!(matches!(
        report.outcome("host_parts_agree_with_display_rows"),
        Some(CaseOutcome::Inapplicable { .. })
    ));
}

#[tokio::test]
async fn host_parts_assistant_display_and_read_facts_agree() {
    let report = run(&displaying(Defects {
        display_host: Some("assistant"),
        ..Defects::default()
    }))
    .await;
    for name in [
        "display_row_is_the_profile_projection",
        "host_parts_agree_with_display_rows",
    ] {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn host_parts_display_projection_still_rejects_other_differences_by_name() {
    let report = run(&displaying(Defects {
        display_host: Some("projection"),
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, "display_row_is_the_profile_projection")
        .contains("anthropic-messages's projection"));
}

#[tokio::test]
async fn pi_display_projection_accepts_runtime_roles_and_rejects_user_relabeling() {
    let report = run(&displaying(Defects {
        display_pi_profile: true,
        ..Defects::default()
    }))
    .await;
    assert_eq!(
        report.outcome("display_row_is_the_profile_projection"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    let report = run(&displaying(Defects {
        display_pi_profile: true,
        display_pi_wrong_role: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, "display_row_is_the_profile_projection").contains("pi's projection"));
}

#[tokio::test]
async fn opencode_v2_display_projection_preserves_notices_and_rejects_user_relabeling() {
    let report = run(&displaying(Defects {
        display_opencode_v2_profile: true,
        ..Defects::default()
    }))
    .await;
    assert_eq!(
        report.outcome("display_row_is_the_profile_projection"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    let report = run(&displaying(Defects {
        display_opencode_v2_profile: true,
        display_opencode_v2_wrong_role: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, "display_row_is_the_profile_projection")
        .contains("opencode-v2's projection"));
}

#[tokio::test]
async fn gemini_steps_display_projection_accepts_tool_steps_and_rejects_user_relabeling() {
    let report = run(&displaying(Defects {
        display_gemini_steps_profile: true,
        ..Defects::default()
    }))
    .await;
    assert_eq!(
        report.outcome("display_row_is_the_profile_projection"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    let report = run(&displaying(Defects {
        display_gemini_steps_profile: true,
        display_gemini_steps_wrong_role: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, "display_row_is_the_profile_projection")
        .contains("gemini-steps's projection"));
}

fn gemini_tool_media_subject(declare_tool_media_refs: bool) -> FakeSubject {
    let mut subject = media_reference_subject(None);
    subject.defects.display_gemini_steps_profile = true;
    subject.capabilities.insert(Capability::HistoryDisplay);
    if declare_tool_media_refs {
        subject.capabilities.insert(Capability::ToolMediaRefs);
    }
    subject
}

fn assert_gemini_case_failed(report: &SuiteReport, case: &str, says: &str) -> String {
    let reason = failed(report, case);
    assert!(reason.contains(says), "{case} (wanted {says:?}): {reason}");
    assert!(
        report.render().contains(&format!("FAIL {case}")),
        "{case} is not reported by name in the rendered report"
    );
    reason
}

#[tokio::test]
async fn gemini_steps_tool_media_faithful_runner_passes_media_and_display_cases() {
    let report = run(&gemini_tool_media_subject(true)).await;
    for name in [
        "media_descriptors_image_bytes",
        "media_descriptors_nested_media",
        "media_descriptors_pairing",
        "media_descriptors_full_content_digests",
        "media_descriptors_inline_unchanged",
        "media_descriptors_provider_rows",
        "media_refs_media_are_refs",
        "media_refs_large_payloads_inline",
        "media_refs_descriptor_digests",
        "tool_media_refs_requested",
        "tool_media_refs_invalid_params",
        "display_row_is_the_profile_projection",
    ] {
        assert_passed(&report, name);
    }
}

#[tokio::test]
async fn gemini_steps_tool_media_kit_rejects_element_without_inline_data() {
    for case_name in [
        "media_refs_media_are_refs",
        "media_descriptors_nested_media",
        "display_row_is_the_profile_projection",
    ] {
        let mut subject = gemini_tool_media_subject(true);
        subject.defects.media = Some("gemini_part_without_inline_data");
        subject.descriptor_case = Some(case_name);
        let report = run(&subject).await;
        assert_gemini_case_failed(&report, case_name, "only inlineData");
    }
}

#[tokio::test]
async fn gemini_steps_tool_media_kit_rejects_parts_without_tool_media_refs() {
    let subject = gemini_tool_media_subject(false);
    let report = run(&subject).await;
    for case_name in [
        "media_refs_media_are_refs",
        "media_refs_large_payloads_inline",
        "media_descriptors_nested_media",
        "display_row_is_the_profile_projection",
    ] {
        assert_gemini_case_failed(&report, case_name, "tool_media_refs");
    }
    for name in [
        "tool_media_refs_requested",
        "tool_media_refs_invalid_params",
    ] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
            "{name} must not run on a non-declaring runner: {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn gemini_steps_tool_media_kit_rejects_empty_parts_and_bad_ref_shapes() {
    for (defect, case_name, says) in [
        (
            "gemini_parts_empty",
            "media_refs_media_are_refs",
            "non-empty array",
        ),
        (
            "gemini_parts_empty",
            "display_row_is_the_profile_projection",
            "non-empty array",
        ),
        (
            "gemini_refs_inline_bytes",
            "media_refs_media_are_refs",
            "must be a media_ref",
        ),
        (
            "gemini_ref_with_part",
            "media_refs_media_are_refs",
            "carry part",
        ),
        (
            "gemini_inline_drops_parts",
            "tool_media_refs_requested",
            "presence or element count differs",
        ),
        (
            "gemini_tool_media_changes_text",
            "tool_media_refs_requested",
            "changed a gemini-steps message",
        ),
    ] {
        let mut subject = gemini_tool_media_subject(true);
        subject.defects.media = Some(defect);
        subject.descriptor_case = Some(case_name);
        let report = run(&subject).await;
        assert_gemini_case_failed(&report, case_name, says);
    }
}

#[tokio::test]
async fn opencode_v2_display_withholds_unfinished_messages() {
    let report = run(&displaying(Defects {
        display_opencode_v2_profile: true,
        ..Defects::default()
    }))
    .await;
    assert_eq!(
        report.outcome("display_pages_carry_finished_messages_only"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    let report = run(&displaying(Defects {
        display_opencode_v2_profile: true,
        display_in_progress_row: true,
        ..Defects::default()
    }))
    .await;
    assert!(
        matches!(
            report.outcome("display_pages_carry_finished_messages_only"),
            Some(CaseOutcome::Failed { .. })
        ),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn a_runner_written_display_row_without_model_fails_by_name() {
    let report = run(&displaying(Defects {
        display_drops_model: true,
        ..Defects::default()
    }))
    .await;
    fails_only(
        &report,
        &["display_own_run_records_model"],
        "carries no model",
    );
}

#[tokio::test]
async fn imported_assistant_display_rows_may_have_unknown_model() {
    let mut subject = displaying(Defects::default());
    subject.host_prefix_everywhere = 2;
    let report = run(&subject).await;
    assert_eq!(
        report.outcome("display_row_is_the_profile_projection"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    assert_eq!(
        report.outcome("display_own_run_records_model"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn a_cut_inside_a_character_fails_the_cut_case() {
    let report = run(&displaying(Defects {
        display_cut_lossy: true,
        ..Defects::default()
    }))
    .await;
    fails_only(
        &report,
        &["display_limits_cut_on_a_utf8_boundary"],
        "UTF-8 character boundary",
    );
}

#[tokio::test]
async fn a_cut_without_its_flag_fails_the_cut_case() {
    let report = run(&displaying(Defects {
        display_cut_unflagged: true,
        ..Defects::default()
    }))
    .await;
    fails_only(
        &report,
        &["display_limits_cut_on_a_utf8_boundary"],
        "arguments_truncated or truncated",
    );
}

#[tokio::test]
async fn a_default_cut_fails_the_whole_content_case() {
    let report = run(&displaying(Defects {
        display_default_limits: true,
        ..Defects::default()
    }))
    .await;
    fails_only(
        &report,
        &["display_without_limits_is_whole"],
        "absent limits mean whole content",
    );
}

#[tokio::test]
async fn a_row_for_the_step_in_flight_fails_the_finished_only_case() {
    let report = run(&displaying(Defects {
        display_in_progress_row: true,
        ..Defects::default()
    }))
    .await;
    fails_only(
        &report,
        &["display_pages_carry_finished_messages_only"],
        "finished messages only",
    );
}

#[tokio::test]
async fn a_client_message_id_in_the_default_read_fails_its_case() {
    let report = run(&displaying(Defects {
        client_id_in_read: true,
        ..Defects::default()
    }))
    .await;
    fails_only(
        &report,
        &["client_message_id_on_display_rows_never_in_read"],
        "never in a session.read entry",
    );
}

#[tokio::test]
async fn a_resend_with_another_client_message_id_accepted_fails_its_case() {
    let report = run(&displaying(Defects {
        client_id_reuse_accepted: true,
        ..Defects::default()
    }))
    .await;
    fails_only(
        &report,
        &["client_message_id_resend_with_another_id_refused"],
        "not refused",
    );
}

#[tokio::test]
async fn a_missing_tool_finished_fails_the_lifecycle_case() {
    let report = run(&displaying(Defects {
        live_tool_finished_missing: true,
        ..Defects::default()
    }))
    .await;
    // The call replayed from untimed history has no tool_finished either.
    fails_only(
        &report,
        &[
            "live_message_and_tool_events_durable",
            "live_untimed_history_call_leaves_times_out",
        ],
        "tool_finished",
    );
}

#[tokio::test]
async fn an_invented_time_for_an_untimed_call_fails_the_untimed_case() {
    let report = run(&displaying(Defects {
        live_tool_time_invented: true,
        ..Defects::default()
    }))
    .await;
    fails_only(
        &report,
        &["live_untimed_history_call_leaves_times_out"],
        "never invents one",
    );
}

#[tokio::test]
async fn a_missing_run_finished_fails_the_run_events_case() {
    let report = run(&displaying(Defects {
        live_run_finished_missing: true,
        ..Defects::default()
    }))
    .await;
    fails_only(&report, &["live_run_events"], "run_finished");
}

#[tokio::test]
async fn an_attach_without_the_step_replay_fails_the_attach_case() {
    let report = run(&displaying(Defects {
        live_attach_skips_replay: true,
        ..Defects::default()
    }))
    .await;
    // The stream-order case reads its display frames from the same replay,
    // so it has none to number and fails too.
    fails_only(
        &report,
        &[
            "live_attach_replays_the_current_step",
            "live_attach_replays_step_controls",
            "live_seq_rises_across_lanes",
        ],
        "display",
    );
}

#[tokio::test]
async fn a_seq_per_lane_fails_the_stream_order_case() {
    let report = run(&displaying(Defects {
        live_seq_per_lane: true,
        ..Defects::default()
    }))
    .await;
    fails_only(
        &report,
        &[
            "live_seq_rises_across_lanes",
            "live_attach_replays_step_controls",
        ],
        "rising by one per frame",
    );
}

#[tokio::test]
async fn live_attach_without_controls_fails_the_step_controls_case() {
    let report = run(&displaying(Defects {
        live_attach_skips_controls: true,
        ..Defects::default()
    }))
    .await;
    fails_only(
        &report,
        &["live_attach_replays_step_controls"],
        "before the display snapshot",
    );
}

#[tokio::test]
async fn live_attach_with_earlier_controls_fails_the_step_controls_case() {
    let report = run(&displaying(Defects {
        live_attach_earlier_controls: true,
        ..Defects::default()
    }))
    .await;
    fails_only(
        &report,
        &["live_attach_replays_step_controls"],
        "current step's durable controls",
    );
}

#[tokio::test]
async fn live_attach_with_late_controls_fails_the_step_controls_case() {
    let report = run(&displaying(Defects {
        live_attach_controls_after_snapshot: true,
        ..Defects::default()
    }))
    .await;
    fails_only(
        &report,
        &["live_attach_replays_step_controls"],
        "before the display snapshot",
    );
}

#[tokio::test]
async fn live_attach_with_idle_replay_fails_the_idle_case() {
    let report = run(&displaying(Defects {
        live_attach_idle_replays: true,
        ..Defects::default()
    }))
    .await;
    fails_only(
        &report,
        &["live_attach_idle_unchanged"],
        "idle live attach replays control events",
    );
}

#[tokio::test]
async fn live_attach_step_controls_need_a_held_tool_fixture() {
    let mut subject = displaying(Defects::default());
    subject.capabilities.remove(&Capability::HoldToolCalls);
    let report = run(&subject).await;
    assert_eq!(
        report.outcome("live_attach_replays_step_controls"),
        Some(&CaseOutcome::Skipped {
            missing: vec![Capability::HoldToolCalls],
        })
    );
    assert_eq!(
        report.outcome("live_attach_idle_unchanged"),
        Some(&CaseOutcome::Passed)
    );
}

/// The `run_cause`, interrupt-grant, named-sender string and display
/// `sender` cases.
const SENDER_AND_CAUSE_CASES: &[&str] = &[
    "run_cause_queued_start_names_its_send",
    "run_cause_send_started_runs_never_omit_send_id",
    "run_cause_interrupt_names_the_new_send",
    "delivery_order_ungranted_interrupt_refused",
    "delivery_order_granted_interrupt_interrupts",
    "delivery_order_named_sender_queue_string_admitted",
    "display_row_names_the_sender_never_in_read",
];

/// A fake declaring the display and live groups, `run_cause`,
/// `delivery_order` and `interrupt`.
fn sending(defects: Defects) -> FakeSubject {
    let mut subject = displaying(defects);
    subject
        .capabilities
        .extend([Capability::DeliveryOrder, Capability::Interrupt]);
    subject
}

/// Each of `failing` failed with a reason holding `says`, and every other
/// sender and run-cause case passed.
fn only_sender_cases_fail(report: &SuiteReport, failing: &[&str], says: &str) {
    for case in SENDER_AND_CAUSE_CASES {
        if failing.contains(case) {
            let reason = failed(report, case);
            assert!(reason.contains(says), "{case}: {reason}");
        } else {
            assert_eq!(
                report.outcome(case),
                Some(&CaseOutcome::Passed),
                "{case}\n{}",
                report.render()
            );
        }
    }
}

#[tokio::test]
async fn a_faithful_runner_passes_the_sender_and_run_cause_cases() {
    only_sender_cases_fail(&run(&sending(Defects::default())).await.suite, &[], "");
}

#[tokio::test]
async fn a_queue_id_as_the_run_cause_fails_the_queued_start_case() {
    let report = run(&sending(Defects {
        run_cause_internal_id: true,
        ..Defects::default()
    }))
    .await;
    only_sender_cases_fail(
        &report,
        &["run_cause_queued_start_names_its_send"],
        "never an id the runner made for its queue",
    );
}

#[tokio::test]
async fn an_omitted_run_cause_fails_the_never_omit_case() {
    let report = run(&sending(Defects {
        run_cause_omitted_after_admission: true,
        ..Defects::default()
    }))
    .await;
    only_sender_cases_fail(
        &report,
        &["run_cause_send_started_runs_never_omit_send_id"],
        "never omits send_id",
    );
}

#[tokio::test]
async fn naming_the_interrupted_send_fails_the_interrupt_cause_case() {
    let report = run(&sending(Defects {
        run_cause_names_interrupted: true,
        ..Defects::default()
    }))
    .await;
    only_sender_cases_fail(
        &report,
        &["run_cause_interrupt_names_the_new_send"],
        "never the send of the run it interrupted",
    );
}

#[tokio::test]
async fn an_ungranted_interrupt_admitted_fails_its_case() {
    let report = run(&sending(Defects {
        order_interrupt_grant_ignored: true,
        ..Defects::default()
    }))
    .await;
    only_sender_cases_fail(
        &report,
        &["delivery_order_ungranted_interrupt_refused"],
        "not refused",
    );
}

#[tokio::test]
async fn a_granted_interrupt_refused_fails_its_case() {
    let report = run(&sending(Defects {
        order_interrupt_owner_only: true,
        ..Defects::default()
    }))
    .await;
    only_sender_cases_fail(
        &report,
        &["delivery_order_granted_interrupt_interrupts"],
        "a granted interrupt is admitted",
    );
}

#[tokio::test]
async fn a_named_sender_queue_string_refused_fails_its_case() {
    let report = run(&sending(Defects {
        order_named_sender_strings_refused: true,
        ..Defects::default()
    }))
    .await;
    only_sender_cases_fail(
        &report,
        &["delivery_order_named_sender_queue_string_admitted"],
        "stands for [idle_start]",
    );
}

#[tokio::test]
async fn a_sender_in_the_default_read_fails_the_sender_case() {
    let report = run(&sending(Defects {
        sender_in_read: true,
        ..Defects::default()
    }))
    .await;
    only_sender_cases_fail(
        &report,
        &["display_row_names_the_sender_never_in_read"],
        "never in a session.read entry",
    );
}

#[tokio::test]
async fn without_interrupt_the_interrupt_cases_cannot_be_asked() {
    let mut subject = sending(Defects::default());
    subject.capabilities.remove(&Capability::Interrupt);
    let report = run(&subject).await;
    for case in INTERRUPT_CASES {
        assert!(
            matches!(
                report.outcome(case),
                Some(CaseOutcome::Inapplicable { reason }) if reason.contains("interrupt")
            ),
            "{case}\n{}",
            report.render()
        );
    }
}

/// The provider-set rewrite-ride wait cases.
const RIDE_WAIT_CASES: &[&str] = &[];

/// Each of `failing` failed with a reason holding `says`, and every other
/// ride-wait case passed.
fn only_ride_cases_fail(report: &SuiteReport, failing: &[&str], says: &str) {
    for case in RIDE_WAIT_CASES {
        if failing.contains(case) {
            let reason = failed(report, case);
            assert!(reason.contains(says), "{case}: {reason}");
        } else {
            assert_eq!(
                report.outcome(case),
                Some(&CaseOutcome::Passed),
                "{case}\n{}",
                report.render()
            );
        }
    }
}

#[tokio::test]
async fn a_faithful_runner_passes_the_ride_wait_cases() {
    only_ride_cases_fail(
        &run(&FakeSubject::new(Defects::default())).await.suite,
        &[],
        "",
    );
}

fn attachment_subject(defect: &'static str) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        attachments: defect,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::Attachments);
    subject.capabilities.insert(Capability::DeliveryOrder);
    subject.enable_retention();
    subject
}

fn media_only_subject(defect: &'static str) -> FakeSubject {
    let mut subject = attachment_subject(defect);
    subject.capabilities.insert(Capability::MediaOnlySend);
    subject.claim_process_kill = true;
    subject
}

#[tokio::test]
async fn media_only_send_reference_fake() {
    for data_url in [false, true] {
        let mut subject = media_only_subject("");
        subject.data_url_media = data_url;
        subject.defects.attachments_store_data_url = data_url;
        let report = run(&subject).await;
        assert_eq!(
            report.outcome("media_only_send"),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
        assert_none_failed_but(&report, &[]);
    }
    println!("PASS media_only_send: absent and empty prompts store media alone");
}

async fn media_only_fault(defect: &'static str, expected: &str) {
    let control = run(&media_only_subject("")).await;
    assert_eq!(
        control.outcome("media_only_send"),
        Some(&CaseOutcome::Passed),
        "{}",
        control.render()
    );
    let report = run(&media_only_subject(defect)).await;
    let reason = failed(&report, "media_only_send");
    assert!(reason.contains(expected), "{defect}: {reason}");
    assert_none_failed_but(&report, &["media_only_send"]);
    println!("FAIL media_only_send ({defect}): {reason}");
}

#[tokio::test]
async fn media_only_send_refusal_fails_by_name() {
    media_only_fault("media_only_send_refused", "invalid_params").await;
}

#[tokio::test]
async fn media_only_send_empty_text_fails_by_name() {
    media_only_fault("media_only_send_empty_text", "stored a text part").await;
}

#[tokio::test]
async fn media_only_send_is_inapplicable_without_group_or_upload_fixture() {
    for (subject, reason) in [
        (attachment_subject(""), "media_only_send"),
        (
            media_only_subject("media_only_send_no_upload_fixture"),
            "committed-upload fixture",
        ),
    ] {
        let report = run(&subject).await;
        assert!(
            matches!(report.outcome("media_only_send"), Some(CaseOutcome::Inapplicable { reason: got }) if got.contains(reason)),
            "{}",
            report.render()
        );
        println!("N/A media_only_send: {reason}");
    }
}

#[tokio::test]
async fn attachments_reference_fake() {
    let report = run(&attachment_subject("")).await;
    for case in CASES
        .iter()
        .filter(|case| case.name.starts_with("attachments_"))
    {
        assert_passed(&report, case.name);
    }
}

#[tokio::test]
async fn attachments_inline_identities_optional() {
    for variant in [
        "attachments_inline_identities_omitted",
        "attachments_inline_digest_omitted",
        "attachments_inline_part_digests_omitted",
    ] {
        let report = run(&attachment_subject_with(variant)).await;
        for case in CASES
            .iter()
            .filter(|case| case.name.starts_with("attachments_"))
        {
            assert_eq!(
                report.outcome(case.name),
                Some(&CaseOutcome::Passed),
                "{variant}: {}\n{}",
                case.name,
                report.render()
            );
        }
        assert_none_failed_but(&report, &[]);
    }
}

#[tokio::test]
async fn attachments_inline_wrong_digest_fails_by_name() {
    attachment_read_fault(
        "attachments_inline_digest",
        "media rendering changed stored content digest",
    )
    .await;
}

#[tokio::test]
async fn attachments_inline_wrong_part_digests_fail_by_name() {
    attachment_read_fault(
        "attachments_inline_part_digests",
        "media rendering changed stored part digests",
    )
    .await;
}

macro_rules! attachment_control {
    ($name:ident) => {
        #[tokio::test]
        async fn $name() {
            let report = run(&attachment_subject("")).await;
            assert_passed(&report, stringify!($name));
        }
    };
}

/// One fault and the exact reason it must give, in each of the two read cases
/// (the tool-result one nests the media in a tool result), and nothing else
/// failed. This mirrors the external check the read cases and their faults
/// exist for.
async fn attachment_read_fault(defect: &'static str, reason: &str) {
    let report = run(&attachment_subject_with(defect)).await;
    eprintln!("REPORT {defect}: {}", report.render());
    for name in ["attachments_default_read", "attachments_tool_result"] {
        let got = failed(&report, name);
        println!("{name}: {got}");
        assert!(got.contains(reason), "{name} ({defect}): {got}");
    }
    assert_none_failed_but(
        &report,
        &["attachments_default_read", "attachments_tool_result"],
    );
}

/// The attachments fake carrying one read fault, with the process kill every
/// run of the suite wants.
fn attachment_subject_with(defect: &'static str) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        attachments: defect,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::Attachments);
    subject.capabilities.insert(Capability::DeliveryOrder);
    subject.claim_process_kill = true;
    subject.enable_retention();
    subject
}
attachment_control!(attachments_default_read);
attachment_control!(attachments_tool_result);
attachment_control!(attachments_media_unreferenced);
attachment_control!(attachments_commit_sha256);
attachment_control!(attachments_chunk_cap);

#[tokio::test]
async fn attachments_chunk_cap_passes_when_upload_begin_refuses_pdf() {
    let report = run(&attachment_subject_with("attachments_begin_rejects_pdf")).await;
    assert_passed(&report, "attachments_chunk_cap");
}

#[tokio::test]
async fn attachments_model_cases_without_fixtures_are_inapplicable() {
    let mut subject = FakeSubject::new(Defects {
        no_attachment_mime_pair: true,
        no_text_only_attachment_model: true,
        ..Defects::default()
    });
    subject
        .capabilities
        .extend([Capability::Attachments, Capability::Steer]);
    let report = run(&subject).await;
    for (name, expected) in [
        ("attachments_model_mime", "no MIME pair"),
        ("attachments_model_unsupported", "no text-only twin"),
        ("attachments_frozen_model", "no text-only twin"),
    ] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason.contains(expected)),
            "{name}: {:?}",
            report.outcome(name)
        );
    }
    assert_passed(&report, "attachments_chunk_cap");
}

#[tokio::test]
async fn attachment_faults_fail_cases_by_name() {
    // The two read cases share one check over the same replies, so a runner
    // faulty in either of them fails both, and their own deliberate faults
    // (served markers, blocks digests, a stray prompt) redden the pair.
    const READ_CASES: [&str; 2] = ["attachments_default_read", "attachments_tool_result"];
    for spec in CASES
        .iter()
        .filter(|case| case.name.starts_with("attachments_"))
    {
        let report = run(&attachment_subject(spec.name)).await;
        failed(&report, spec.name);
        for other in CASES
            .iter()
            .filter(|case| case.name.starts_with("attachments_") && case.name != spec.name)
        {
            if READ_CASES.contains(&spec.name) && READ_CASES.contains(&other.name) {
                failed(&report, other.name);
                continue;
            }
            assert_passed(&report, other.name);
        }
    }
}

/// The two read cases must pass against a runner whose stored message is a
/// `data:` URL `file` part: it carries the media's sha256 nowhere, which the
/// contract does not require of a runner's own message schema.
#[tokio::test]
async fn attachments_read_cases_pass_when_stored_media_is_a_data_url() {
    let mut subject = FakeSubject::new(Defects {
        attachments_store_data_url: true,
        ..Defects::default()
    });
    subject.data_url_media = true;
    subject.capabilities.insert(Capability::Attachments);
    subject.capabilities.insert(Capability::DeliveryOrder);
    subject.claim_process_kill = true;
    subject.enable_retention();
    let report = run(&subject).await;
    for name in ["attachments_default_read", "attachments_tool_result"] {
        assert_passed(&report, name);
    }
    assert_none_failed_but(&report, &[]);
}

/// Every rule the read cases hold a blocks or descriptors page to has its own
/// faulty runner, and each fails both cases with that rule's reason alone.
#[tokio::test]
async fn attachment_read_rule_faults_fail_by_name() {
    let defaults: [(&'static str, &str); 2] = [
        (
            "attachments_blocks_digest",
            "blocks digest does not identify the stored message",
        ),
        (
            "attachments_blocks_part_digest",
            "part digests do not identify stored parts",
        ),
    ];
    for (defect, reason) in defaults {
        attachment_read_fault(defect, reason).await;
    }
}

#[tokio::test]
async fn attachments_are_inapplicable_without_the_group() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    for spec in CASES
        .iter()
        .filter(|case| case.name.starts_with("attachments_"))
    {
        assert!(
            matches!(report.outcome(spec.name), Some(CaseOutcome::Skipped { missing }) if missing.contains(&Capability::Attachments)),
            "{}: {:?}",
            spec.name,
            report.outcome(spec.name)
        );
    }
}

fn output_refs_subject(defect: Option<&'static str>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        output_refs: defect,
        ..Defects::default()
    });
    subject.output_refs_group = true;
    subject
        .capabilities
        .extend([Capability::HostHistory, Capability::HistoryDisplay]);
    subject
}

#[tokio::test]
async fn numbered_part_cases_without_compaction_are_inapplicable_not_failed() {
    let mut subject = output_refs_subject(None);
    subject.without_compaction_item = true;
    subject.capabilities.insert(Capability::DeliveryOrder);
    let report = run(&subject).await;
    for name in cases_of(&["output_refs_"])
        .into_iter()
        .filter(|name| {
            ![
                "output_refs_unsupported_plan",
                "output_refs_without_compaction_unknown_tag",
            ]
            .contains(name)
        })
        .chain(["delivery_order_template_part_gone_refused"])
    {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("plan.compaction_item") && reason.contains("no part numbers")),
            "{name}\n{}",
            report.render()
        );
    }
    assert_eq!(
        report.outcome("output_refs_without_compaction_unknown_tag"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    println!(
        "output_refs_scanning: {:?}",
        report.outcome("output_refs_scanning")
    );
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn numbered_part_cases_with_compaction_but_missing_numbers_still_fail() {
    let mut subject = output_refs_subject(None);
    subject.defects.shown_part_numbers_missing = true;
    subject.capabilities.insert(Capability::DeliveryOrder);
    let report = run(&subject).await;
    let names: Vec<_> = cases_of(&["output_refs_"])
        .into_iter()
        .filter(|name| {
            ![
                "output_refs_unsupported_plan",
                "output_refs_without_compaction_unknown_tag",
            ]
            .contains(name)
        })
        .chain(["delivery_order_template_part_gone_refused"])
        .collect();
    for name in &names {
        assert!(
            failed(&report, name).contains("no rendered tag")
                || failed(&report, name).contains("no numbered part")
        );
    }
    assert_none_failed_but(&report, &names);
}

#[tokio::test]
async fn output_refs_without_compaction_late_resolution_fails_by_name() {
    let report = run(&output_refs_subject(Some(
        "output_refs_without_compaction_late_resolution",
    )))
    .await;
    let name = "output_refs_without_compaction_unknown_tag";
    assert!(failed(&report, name).contains("changed after a later tool output"));
    println!("{name}: {}", failed(&report, name));
    assert_none_failed_but(&report, &[name]);
}

#[tokio::test]
async fn output_refs_faithful_runner_passes_all_cases() {
    let report = run(&output_refs_subject(None)).await;
    for name in cases_of(&["output_refs_"])
        .into_iter()
        .filter(|name| *name != "output_refs_unsupported_plan")
    {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn shared_output_ref_samples_pass_a_runner_rejecting_duplicate_call_ids() {
    let report = run(&output_refs_subject(None)).await;
    assert_eq!(
        report.outcome("output_refs_shared_samples"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn output_refs_undeclared_group_is_inapplicable() {
    let mut subject = output_refs_subject(None);
    subject.output_refs_group = false;
    subject
        .capabilities
        .extend([Capability::Adopt, Capability::SessionChange]);
    let report = run(&subject).await;
    for name in cases_of(&["output_refs_"])
        .into_iter()
        .filter(|name| *name != "output_refs_unsupported_plan")
    {
        assert!(
            matches!(report.outcome(name),Some(CaseOutcome::Inapplicable { reason }) if reason == "the runner does not declare output_refs"),
            "{name}"
        );
    }
    assert_eq!(
        report.outcome("output_refs_unsupported_plan"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
}

/// A runner that declares output_refs but cannot revert a session or compact
/// one in its host: the rewind and compaction cases report not applicable,
/// by name, and every other output_refs case still passes.
#[tokio::test]
async fn output_refs_without_revert_or_host_compaction_is_inapplicable_not_failed() {
    let mut subject = output_refs_subject(None);
    subject.cannot_revert = true;
    subject.cannot_compact_in_host = true;
    let report = run(&subject).await;
    assert!(
        matches!(report.outcome("output_refs_rewind"), Some(CaseOutcome::Inapplicable { reason }) if reason.starts_with("the adapter cannot revert a session: ")),
        "{}",
        report.render()
    );
    assert!(
        matches!(report.outcome("output_refs_compaction"), Some(CaseOutcome::Inapplicable { reason }) if reason.starts_with("the adapter cannot compact a session in its host: ")),
        "{}",
        report.render()
    );
    for name in cases_of(&["output_refs_"]).into_iter().filter(|name| {
        ![
            "output_refs_unsupported_plan",
            "output_refs_rewind",
            "output_refs_compaction",
        ]
        .contains(name)
    }) {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn output_refs_snapshot_size_accepts_capped_stored_text_with_a_note() {
    let mut subject = output_refs_subject(None);
    subject.defects.output_refs_tool_result_cap = Some((1_048_576, " [truncated]"));
    let report = run(&subject).await;
    assert_eq!(
        report.outcome("output_refs_snapshot_size"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn output_refs_snapshot_size_uses_nonfirst_result_part_tag() {
    let mut subject = output_refs_subject(None);
    subject.defects.output_refs_result_after_text = true;
    let report = run(&subject).await;
    assert_eq!(
        report.outcome("output_refs_snapshot_size"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn output_refs_snapshot_budget_uses_nonfirst_result_part_tag() {
    let mut subject = output_refs_subject(None);
    subject.defects.output_refs_result_after_text = true;
    let report = run(&subject).await;
    assert_eq!(
        report.outcome("output_refs_snapshot_budget"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn output_refs_snapshot_caps_use_stored_sizes_and_name_inapplicability() {
    for cap in [1_048_576, 1_048_512, 512] {
        let mut subject = output_refs_subject(None);
        subject.defects.output_refs_tool_result_cap = Some((cap, ""));
        let report = run(&subject).await;
        assert_eq!(
            report.outcome("output_refs_snapshot_size"),
            Some(&CaseOutcome::Inapplicable {
                reason: format!("the runner stored {cap} bytes of the tool result, so no snapshot exceeds the cap"),
            }),
            "{}",
            report.render()
        );
        let budget = if cap == 512 {
            CaseOutcome::Inapplicable {
                reason: "the runner stored 512 bytes of the tool result, so five snapshots cannot exercise the aggregate budget".into(),
            }
        } else {
            CaseOutcome::Passed
        };
        assert_eq!(
            report.outcome("output_refs_snapshot_budget"),
            Some(&budget),
            "{}",
            report.render()
        );
        assert_none_failed_but(&report, &[]);
    }
}

#[tokio::test]
async fn output_refs_snapshot_size_rejects_metadata_of_uncapped_content() {
    let mut subject = output_refs_subject(None);
    subject.defects.output_refs_tool_result_cap = Some((1_048_576, " [truncated]"));
    subject.defects.output_refs_uncapped_metadata = true;
    let report = run(&subject).await;
    assert_eq!(
        failed(&report, "output_refs_snapshot_size"),
        "large snapshot lacks full size and digest"
    );
    assert_none_failed_but(&report, &["output_refs_snapshot_size"]);
}

#[tokio::test]
async fn output_refs_without_renumbering_is_inapplicable_with_the_adapter_reason() {
    let mut subject = output_refs_subject(None);
    subject.cannot_renumber_output_refs = true;
    let report = run(&subject).await;
    assert_eq!(
        report.outcome("output_refs_writing_request"),
        Some(&CaseOutcome::Inapplicable {
            reason:
                "the adapter cannot renumber output references: the runner has no renumbering event"
                    .into(),
        })
    );
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn output_refs_without_held_install_is_inapplicable_with_the_adapter_reason() {
    let mut subject = output_refs_subject(None);
    subject.cannot_install_output_ref_held = true;
    let report = run(&subject).await;
    assert_eq!(
        report.outcome("output_refs_held_placeholder"),
        Some(&CaseOutcome::Inapplicable {
            reason: "the adapter cannot install a held output reference: the runner has no held-result event".into(),
        })
    );
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn output_refs_without_held_completion_is_inapplicable_with_the_adapter_reason() {
    let mut subject = output_refs_subject(None);
    subject.cannot_complete_output_ref_held = true;
    let report = run(&subject).await;
    assert_eq!(
        report.outcome("output_refs_held_placeholder"),
        Some(&CaseOutcome::Inapplicable {
            reason: "the adapter cannot complete a held output reference: the runner has no late-result event".into(),
        })
    );
    assert_none_failed_but(&report, &[]);
}

macro_rules! output_refs_fault {
    ($test:ident, $case:literal) => {
        #[tokio::test]
        async fn $test() {
            let report = run(&output_refs_subject(Some($case))).await;
            println!("{}: {}", $case, failed(&report, $case));
            assert_none_failed_but(&report, &[$case]);
        }
    };
}
output_refs_fault!(output_refs_fault_scanning, "output_refs_scanning");
output_refs_fault!(
    output_refs_fault_without_compaction_unknown_tag,
    "output_refs_without_compaction_unknown_tag"
);
output_refs_fault!(
    output_refs_fault_shared_samples,
    "output_refs_shared_samples"
);
output_refs_fault!(
    output_refs_fault_writing_request,
    "output_refs_writing_request"
);
output_refs_fault!(
    output_refs_fault_target_reasons,
    "output_refs_target_reasons"
);
output_refs_fault!(
    output_refs_fault_held_placeholder,
    "output_refs_held_placeholder"
);
output_refs_fault!(output_refs_fault_snapshot_size, "output_refs_snapshot_size");
output_refs_fault!(
    output_refs_fault_snapshot_budget,
    "output_refs_snapshot_budget"
);
output_refs_fault!(
    output_refs_fault_descriptor_digest,
    "output_refs_descriptor_digest"
);
output_refs_fault!(output_refs_fault_rewind, "output_refs_rewind");
output_refs_fault!(output_refs_fault_compaction, "output_refs_compaction");
output_refs_fault!(
    output_refs_fault_session_isolation,
    "output_refs_session_isolation"
);
output_refs_fault!(output_refs_fault_slots, "output_refs_slots");
output_refs_fault!(
    output_refs_fault_reference_limit,
    "output_refs_reference_limit"
);
output_refs_fault!(output_refs_fault_read_limits, "output_refs_read_limits");

#[tokio::test]
async fn delivery_order_result_before_staging_fault_is_detected() {
    only_these_fail(
        Capability::DeliveryOrder,
        ORDER_PREFIXES,
        Defects {
            order_before_staging: true,
            ..Defects::default()
        },
        &[(
            "delivery_order_result_before_staging",
            "already-sent result",
        )],
    )
    .await;
}

#[tokio::test]
async fn output_refs_unsupported_plan_acceptance_is_detected() {
    let mut subject = output_refs_subject(Some("output_refs_unsupported_plan"));
    subject.output_refs_group = false;
    subject
        .capabilities
        .extend([Capability::Adopt, Capability::SessionChange]);
    let report = run(&subject).await;
    println!(
        "output_refs_unsupported_plan: {}",
        failed(&report, "output_refs_unsupported_plan")
    );
    assert_none_failed_but(&report, &["output_refs_unsupported_plan"]);
}

#[tokio::test]
async fn output_refs_unsupported_plan_write_before_refusal_is_detected() {
    let mut subject = output_refs_subject(Some("output_refs_unsupported_plan_written"));
    subject.output_refs_group = false;
    let report = run(&subject).await;
    println!(
        "output_refs_unsupported_plan: {}",
        failed(&report, "output_refs_unsupported_plan")
    );
    assert_none_failed_but(&report, &["output_refs_unsupported_plan"]);
}

fn system_text_default_subject(defects: Defects) -> FakeSubject {
    let mut subject = FakeSubject::new(defects);
    subject.capabilities.insert(Capability::SystemTextDefault);
    subject
}

#[tokio::test]
async fn system_text_facts_conforming_runner_passes() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.insert(Capability::Plans);
    subject.plan_facts_group = true;
    let report = run(&subject).await;
    for name in [
        "system_text_host_facts_describe",
        "plan_facts_admitted",
        "system_text_facts_forwarded_unchanged",
        "system_text_facts_legacy_omitted",
        "system_text_facts_malformed_refused",
    ] {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn system_text_facts_incorrect_runners_fail_by_name() {
    for (defects, name) in [
        (
            Defects {
                system_text_facts_rewrites: true,
                ..Defects::default()
            },
            "system_text_facts_forwarded_unchanged",
        ),
        (
            Defects {
                system_text_facts_ignores_opt_in: true,
                ..Defects::default()
            },
            "system_text_facts_legacy_omitted",
        ),
        (
            Defects {
                system_text_facts_accepts_malformed: true,
                ..Defects::default()
            },
            "system_text_facts_malformed_refused",
        ),
        (
            Defects {
                system_text_host_facts_malformed: true,
                ..Defects::default()
            },
            "system_text_host_facts_describe",
        ),
    ] {
        let mut subject = FakeSubject::new(defects);
        subject.capabilities.insert(Capability::Plans);
        subject.plan_facts_group = true;
        let report = run(&subject).await;
        failed(&report, name);
    }
}

#[tokio::test]
async fn plan_facts_checks_require_explicit_group() {
    for declared in [false, true] {
        let mut subject = FakeSubject::new(Defects {
            system_text_facts_refuses: !declared,
            ..Defects::default()
        });
        subject.capabilities.insert(Capability::Plans);
        subject.plan_facts_group = declared;
        let report = run(&subject).await;
        for name in [
            "plan_facts_admitted",
            "system_text_facts_forwarded_unchanged",
            "system_text_facts_legacy_omitted",
            "system_text_facts_malformed_refused",
        ] {
            if declared {
                assert_eq!(
                    report.outcome(name),
                    Some(&CaseOutcome::Passed),
                    "{name}\n{}",
                    report.render()
                );
            } else {
                assert!(
                    matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason == "runner does not declare plan_facts"),
                    "{name}: {:?}",
                    report.outcome(name)
                );
            }
        }
    }
}

#[tokio::test]
async fn plan_facts_refusing_runner_fails_by_name() {
    let mut subject = FakeSubject::new(Defects {
        system_text_facts_refuses: true,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::Plans);
    subject.plan_facts_group = true;
    let report = run(&subject).await;
    assert!(failed(&report, "plan_facts_admitted").contains("system-text facts admission"));
    assert_none_failed_but(
        &report,
        &[
            "plan_facts_admitted",
            "system_text_facts_forwarded_unchanged",
            "system_text_facts_legacy_omitted",
        ],
    );
}

#[tokio::test]
async fn system_text_default_forwarded_unchanged() {
    let report = run(&system_text_default_subject(Defects::default())).await;
    assert_eq!(
        report.outcome("system_text_default_forwarded_unchanged"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn system_text_default_preset_required() {
    let report = run(&system_text_default_subject(Defects::default())).await;
    assert_eq!(
        report.outcome("system_text_default_preset_required"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn system_text_default_invented_preset_fails_by_name() {
    let report = run(&system_text_default_subject(Defects {
        system_text_default_invents_preset: true,
        ..Defects::default()
    }))
    .await;
    let name = "system_text_default_forwarded_unchanged";
    assert!(failed(&report, name).contains("byte-equal"));
    assert_none_failed_but(&report, &[name]);
}

#[tokio::test]
async fn system_text_default_forward_without_capability_fails_by_name() {
    let report = run(&system_text_default_subject(Defects {
        system_text_default_ignores_catalog: true,
        ..Defects::default()
    }))
    .await;
    let name = "system_text_default_preset_required";
    assert!(failed(&report, name).contains("not refused"));
    assert_none_failed_but(&report, &[name]);
}

#[tokio::test]
async fn system_text_default_undeclared_is_not_applicable() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    for name in [
        "system_text_default_forwarded_unchanged",
        "system_text_default_preset_required",
    ] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason == "runner does not declare system_text_default")
        );
    }
}

fn step_event_subject(defects: Defects, granularity: &str, history_key: &str) -> FakeSubject {
    let mut subject = FakeSubject::new(defects);
    subject.capabilities.insert(Capability::StepEvents);
    subject.step_event_policy =
        cortexkit_role_llm_runner::step_events::StepEvents::new(granularity, history_key);
    subject
}

#[tokio::test]
async fn step_events_faithful_runner_passes_both_granularities_and_history_keys() {
    for granularity in ["per_attempt", "per_completed_step"] {
        for history_key in ["step_ref", "harness"] {
            let report = run(&step_event_subject(
                Defects::default(),
                granularity,
                history_key,
            ))
            .await;
            for name in cases_of(&["step_events_"]) {
                assert_eq!(
                    report.outcome(name),
                    Some(&CaseOutcome::Passed),
                    "{granularity}/{history_key}: {name}\n{}",
                    report.render()
                );
            }
            assert_none_failed_but(&report, &[]);
        }
    }
}

#[tokio::test]
async fn step_events_stopped_step_case_rejects_duplicate_estimate_by_name() {
    let report = run(&step_event_subject(
        Defects {
            stopped_event_duplicates_estimate: true,
            ..Defects::default()
        },
        "per_attempt",
        "step_ref",
    ))
    .await;
    let reason = failed(&report, STOPPED_STEP_EVENT_CASE);
    assert!(reason.contains("invalid or missing estimated"), "{reason}");
    assert_none_failed_but(&report, &[STOPPED_STEP_EVENT_CASE]);
}

#[tokio::test]
async fn step_events_accept_refusal_fallback_without_category() {
    let report = run(&step_event_subject(
        Defects {
            step_events_fallback: Some(
                r#"{"by":"provider","requested_model":"requested","cause":"refused_here","refused_attempts":[{"model":"requested"}]}"#,
            ),
            ..Defects::default()
        },
        "per_attempt",
        "step_ref",
    ))
    .await;
    for name in cases_of(&["step_events_"]) {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn step_events_reject_invalid_refusal_fallback_category_by_name() {
    for fallback in [
        r#"{"by":"provider","requested_model":"requested","cause":"round","category":""}"#,
        r#"{"by":"provider","requested_model":"requested","cause":"round","category":"Uppercase"}"#,
    ] {
        let report = run(&step_event_subject(
            Defects {
                step_events_fallback: Some(fallback),
                ..Defects::default()
            },
            "per_attempt",
            "step_ref",
        ))
        .await;
        // The fake puts this refusal fallback on its completed step events,
        // not on the separately recorded stopped step.
        let names = [
            "step_events_one_per_recorded_step",
            "step_events_match_durable_position",
            "step_events_after_durability",
        ];
        for name in &names {
            let reason = failed(&report, name);
            assert!(reason.contains("fallback.category"), "{name}: {reason}");
        }
        assert_eq!(
            report.outcome(STOPPED_STEP_EVENT_CASE),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
        assert_none_failed_but(&report, &names);
    }
}

#[tokio::test]
async fn step_events_duplicate_fails_only_count_case() {
    let report = run(&step_event_subject(
        Defects {
            step_events_duplicate: true,
            ..Defects::default()
        },
        "per_attempt",
        "step_ref",
    ))
    .await;
    let name = "step_events_one_per_recorded_step";
    let reason = failed(&report, name);
    println!("{name}: {reason}");
    assert!(reason.contains("one event per recorded step"), "{reason}");
    assert_none_failed_but(&report, &[name]);
}

#[tokio::test]
async fn step_events_off_by_one_fails_only_position_case() {
    let report = run(&step_event_subject(
        Defects {
            step_events_wrong_position: true,
            ..Defects::default()
        },
        "per_attempt",
        "step_ref",
    ))
    .await;
    let name = "step_events_match_durable_position";
    let reason = failed(&report, name);
    println!("{name}: {reason}");
    assert!(
        reason.contains("differs from native durable position"),
        "{reason}"
    );
    assert_none_failed_but(&report, &[name]);
}

#[tokio::test]
async fn step_events_early_publish_fails_only_durability_case() {
    let report = run(&step_event_subject(
        Defects {
            step_events_before_durability: true,
            ..Defects::default()
        },
        "per_attempt",
        "step_ref",
    ))
    .await;
    let name = "step_events_after_durability";
    let reason = failed(&report, name);
    println!("{name}: {reason}");
    assert!(reason.contains("before its record was durable"), "{reason}");
    assert_none_failed_but(&report, &[name]);
}

#[tokio::test]
async fn step_events_missing_adapter_evidence_fails_by_name() {
    let report = run(&step_event_subject(
        Defects {
            step_events_no_evidence: true,
            ..Defects::default()
        },
        "per_attempt",
        "step_ref",
    ))
    .await;
    let names = cases_of(&["step_events_"]);
    for name in &names {
        assert!(failed(&report, name).contains("evidence unavailable"));
    }
    assert_none_failed_but(&report, &names);
}

#[tokio::test]
async fn step_events_undeclared_reports_each_case_by_name() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    for name in cases_of(&["step_events_"]) {
        if name == STOPPED_STEP_EVENT_CASE {
            assert_eq!(
                report.outcome(name),
                Some(&CaseOutcome::Inapplicable {
                    reason: "step_events is not declared".into()
                })
            );
            continue;
        }
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Skipped { missing }) if missing.contains(&Capability::StepEvents)),
            "{name}: {:?}",
            report.outcome(name)
        );
    }
}

#[tokio::test]
async fn step_events_malformed_rewrite_facts_are_refused_by_name() {
    for (member, value) in [
        ("account_ref", r#""""#),
        ("account_ref", r#""account name""#),
        (
            "account_ref",
            r#""AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA""#,
        ),
        (
            "account_ref",
            r#""gggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggg""#,
        ),
        ("tools_digest", r#""bad\ndigest""#),
        ("system_digest", r#""é""#),
        ("signed_floor", r#""entry id""#),
        ("warm_up", r#""true""#),
        ("view_version", "-1"),
        ("view_version", "1.5"),
        ("view_version", "18446744073709551616"),
    ] {
        let report = run(&step_event_subject(
            Defects {
                step_events_malformed_rewrite_member: Some((member, value)),
                ..Defects::default()
            },
            "per_attempt",
            "step_ref",
        ))
        .await;
        let names = cases_of(&["step_events_"]);
        for name in &names {
            let reason = failed(&report, name);
            assert!(
                reason.contains("step.finished.v1"),
                "{name}: {member}: {reason}"
            );
        }
        assert_none_failed_but(&report, &names);
    }
}

#[tokio::test]
async fn step_events_content_members_are_refused_by_name() {
    for member in ["prompt", "project_root"] {
        let report = run(&step_event_subject(
            Defects {
                step_events_content_member: Some(member),
                ..Defects::default()
            },
            "per_attempt",
            "step_ref",
        ))
        .await;
        let names = cases_of(&["step_events_"]);
        for name in &names {
            let reason = failed(&report, name);
            assert!(
                reason.contains("unknown field") && reason.contains(member),
                "{name}: {reason}"
            );
        }
        assert_none_failed_but(&report, &names);
    }
}

#[tokio::test]
async fn step_events_subject_publisher_mismatch_is_refused_by_name() {
    let report = run(&step_event_subject(
        Defects {
            step_events_wrong_publisher: true,
            ..Defects::default()
        },
        "per_attempt",
        "step_ref",
    ))
    .await;
    let names = cases_of(&["step_events_"]);
    for name in &names {
        assert!(failed(&report, name).contains("subject publisher"));
    }
    assert_none_failed_but(&report, &names);
}

#[tokio::test]
async fn step_events_missing_attempt_id_is_refused_by_name() {
    let report = run(&step_event_subject(
        Defects {
            step_events_missing_attempt_id: true,
            ..Defects::default()
        },
        "per_attempt",
        "step_ref",
    ))
    .await;
    let names = cases_of(&["step_events_"]);
    for name in &names {
        assert!(failed(&report, name).contains("invalid or missing attempt_id"));
    }
    assert_none_failed_but(&report, &names);
}

#[tokio::test]
async fn step_events_wrong_attempt_id_fails_by_name() {
    let report = run(&step_event_subject(
        Defects {
            step_events_wrong_attempt_id: true,
            ..Defects::default()
        },
        "per_attempt",
        "step_ref",
    ))
    .await;
    let name = "step_events_match_durable_position";
    let reason = failed(&report, name);
    assert!(
        reason.contains("attempt_id differs from the native durable record"),
        "{reason}"
    );
    assert!(failed(&report, "step_events_one_per_recorded_step")
        .contains("one event per recorded step"));
    assert_none_failed_but(&report, &[name, "step_events_one_per_recorded_step"]);
}

/// A fake declaring `call_identity`, with display history and live events
/// for the cases to read.
fn call_identity_subject(defects: Defects) -> FakeSubject {
    let mut subject = FakeSubject::new(defects);
    subject.call_identity_group = true;
    subject.capabilities.extend([
        Capability::HostHistory,
        Capability::HistoryDisplay,
        Capability::LiveEvents,
    ]);
    subject
}

/// A runner whose display keys can be checked through run.tool_calls,
/// without claiming session.read's per-call dispatch attribution.
fn call_identity_run_tool_calls_subject(defects: Defects) -> FakeSubject {
    let mut subject = call_identity_subject(defects);
    subject
        .capabilities
        .remove(&Capability::DispatchAttribution);
    subject.capabilities.insert(Capability::RunToolCalls);
    subject
}

const CALL_KEY_CASE: &str = "call_identity_key_matches_attribution";
const PIN_CASE: &str = "call_identity_pin_frozen_at_dispatch";
const DENIED_CASE: &str = "call_identity_denied_call_has_no_pin";
const IMPORTED_CASE: &str = "call_identity_imported_call_carrier";

const CALL_OUTCOMES_MEMBERS: &str = "call_outcomes_members_and_order";
const CALL_OUTCOMES_STABLE: &str = "call_outcomes_nothing_else_moves";
const CALL_OUTCOMES_RETAINED: &str = "call_outcomes_never_withdrawn";
const CALL_OUTCOMES_RESTART: &str = "call_outcomes_survives_restart";

fn call_outcomes_subject(defect: Option<&'static str>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        call_outcomes: defect,
        ..Defects::default()
    });
    subject.call_outcomes_group = defect != Some("undeclared_leak");
    subject.capabilities.extend([
        Capability::ReadDisplayFacts,
        Capability::HostHistory,
        Capability::HistoryDisplay,
        Capability::LiveEvents,
    ]);
    subject
}

#[tokio::test]
async fn call_outcomes_faithful_runner_passes_on_each_surface_and_without_live_events() {
    for omitted in [
        None,
        Some(Capability::ReadDisplayFacts),
        Some(Capability::HistoryDisplay),
        Some(Capability::HostHistory),
        Some(Capability::LiveEvents),
    ] {
        let mut subject = call_outcomes_subject(None);
        if let Some(capability) = omitted {
            subject.capabilities.remove(&capability);
        }
        let report = run(&subject).await;
        for name in [
            CALL_OUTCOMES_MEMBERS,
            CALL_OUTCOMES_STABLE,
            CALL_OUTCOMES_RETAINED,
            CALL_OUTCOMES_RESTART,
        ] {
            assert_eq!(
                report.outcome(name),
                Some(&CaseOutcome::Passed),
                "{name} without {omitted:?}\n{}",
                report.render()
            );
        }
        assert_none_failed_but(&report, &[]);
    }
}

#[tokio::test]
async fn call_outcomes_members_reject_late_or_inconsistent_facts() {
    for defect in ["withheld", "early_event", "different_value"] {
        let report = run(&call_outcomes_subject(Some(defect))).await;
        let reason = failed(&report, CALL_OUTCOMES_MEMBERS);
        assert!(
            reason.contains("first call on session.read before results: expected"),
            "{defect}: {reason}"
        );
    }
}

#[tokio::test]
async fn call_outcomes_stable_rejects_rewrite_version() {
    let report = run(&call_outcomes_subject(Some("history_version"))).await;
    assert!(failed(&report, CALL_OUTCOMES_STABLE).contains("history_version changed"));
    assert_none_failed_but(&report, &[CALL_OUTCOMES_STABLE]);
}

#[tokio::test]
async fn call_outcomes_retention_rejects_withdrawal_and_restart_loss() {
    let report = run(&call_outcomes_subject(Some("withdrawn"))).await;
    assert!(failed(&report, CALL_OUTCOMES_RETAINED).contains("changed or disappeared"));
    assert_none_failed_but(&report, &[CALL_OUTCOMES_RETAINED, CALL_OUTCOMES_RESTART]);

    let report = run(&call_outcomes_subject(Some("lost_on_restart"))).await;
    assert!(failed(&report, CALL_OUTCOMES_RESTART).contains("after runner restart"));
    assert_none_failed_but(&report, &[CALL_OUTCOMES_RESTART]);
}

#[tokio::test]
async fn call_outcomes_non_declaring_is_inapplicable_but_leaks_fail_by_name() {
    let mut subject = call_outcomes_subject(None);
    subject.call_outcomes_group = false;
    subject.capabilities.remove(&Capability::HostHistory);
    let report = run(&subject).await;
    for name in [
        CALL_OUTCOMES_MEMBERS,
        CALL_OUTCOMES_STABLE,
        CALL_OUTCOMES_RETAINED,
        CALL_OUTCOMES_RESTART,
    ] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason == "runner does not declare call_outcomes"),
            "{name}\n{}",
            report.render()
        );
    }

    let report = run(&call_outcomes_subject(Some("undeclared_leak"))).await;
    assert!(failed(&report, CALL_OUTCOMES_MEMBERS)
        .contains("without call_outcomes on session.read unexpectedly serves outcome"));
}

#[tokio::test]
async fn call_identity_imported_carrier_faithful_read_surfaces_pass() {
    for omitted in [
        None,
        Some(Capability::LiveEvents),
        Some(Capability::HistoryDisplay),
    ] {
        let mut subject = call_identity_subject(Defects::default());
        subject.capabilities.insert(Capability::ReadDisplayFacts);
        if let Some(capability) = omitted {
            subject.capabilities.remove(&capability);
        }
        let report = run(&subject).await;
        assert_eq!(
            report.outcome(IMPORTED_CASE),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
        assert_none_failed_but(&report, &[]);
    }
    let map: serde_json::Value = serde_json::from_str(include_str!("../rule-map.json")).unwrap();
    assert_eq!(
        map["call_identity.imported_call_carrier"]["case"],
        IMPORTED_CASE
    );
    assert!(include_str!("../../cortexkit-role-llm-runner/CONTRACT.md")
        .contains("- [pinned] `call_identity.imported_call_carrier`:"));
}

#[tokio::test]
async fn call_identity_imported_carrier_without_seed_hook_is_inapplicable() {
    let report = run(&call_identity_subject(Defects {
        call_identity_no_import_hook: true,
        ..Defects::default()
    }))
    .await;
    assert!(
        matches!(report.outcome(IMPORTED_CASE), Some(CaseOutcome::Inapplicable { reason })
        if reason.contains("seed_imported_tool_call")),
        "{}",
        report.render()
    );
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn call_identity_imported_carrier_reminted_key_fails_by_name() {
    let report = run(&call_identity_subject(Defects {
        call_identity_import_remints_key: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, IMPORTED_CASE).contains("changed original call_key"));
    assert_none_failed_but(&report, &[IMPORTED_CASE]);
}

#[tokio::test]
async fn call_identity_imported_carrier_on_own_calls_fails_by_name() {
    let report = run(&call_identity_subject(Defects {
        call_identity_own_carrier: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, IMPORTED_CASE).contains("expected None"));
    assert_none_failed_but(&report, &[IMPORTED_CASE]);
}

#[tokio::test]
async fn call_identity_imported_carrier_dropped_carrier_fails_by_name() {
    let report = run(&call_identity_subject(Defects {
        call_identity_drops_carrier: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, IMPORTED_CASE).contains("conformance-source-runner"));
    assert_none_failed_but(&report, &[IMPORTED_CASE]);
}

#[tokio::test]
async fn call_identity_faithful_runner_passes_every_case() {
    let report = run(&call_identity_subject(Defects::default())).await;
    for name in cases_of(&["call_identity_"]) {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn call_identity_run_tool_calls_runner_passes_every_case() {
    for omitted in [
        None,
        Some(Capability::LiveEvents),
        Some(Capability::HistoryDisplay),
        Some(Capability::RunOps),
    ] {
        let mut subject = call_identity_run_tool_calls_subject(Defects::default());
        if let Some(capability) = omitted {
            subject.capabilities.remove(&capability);
        }
        let report = run(&subject).await;
        for name in [CALL_KEY_CASE, PIN_CASE, DENIED_CASE] {
            assert_eq!(
                report.outcome(name),
                Some(&CaseOutcome::Passed),
                "{name} without {omitted:?}\n{}",
                report.render()
            );
        }
        assert_none_failed_but(&report, &[]);
    }
}

#[tokio::test]
async fn call_identity_run_tool_calls_another_calls_key_fails_by_name() {
    for defects in [
        Defects {
            call_identity_swaps_keys: true,
            ..Defects::default()
        },
        Defects {
            call_identity_live_swaps_keys: true,
            ..Defects::default()
        },
    ] {
        let report = run(&call_identity_run_tool_calls_subject(defects)).await;
        let reason = failed(&report, CALL_KEY_CASE);
        assert!(reason.contains("run.tool_calls exposes"), "{reason}");
        assert_none_failed_but(&report, &[CALL_KEY_CASE]);
    }
}

#[tokio::test]
async fn call_identity_run_tool_calls_denied_key_omitted_fails_by_name() {
    let report = run(&call_identity_run_tool_calls_subject(Defects {
        call_identity_omits_key: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, DENIED_CASE);
    assert!(reason.contains("run.tool_calls exposes"), "{reason}");
    assert!(failed(&report, CALL_KEY_CASE).contains("carries no call_key"));
    assert!(failed(&report, IMPORTED_CASE).contains("changed original call_key"));
    assert_none_failed_but(&report, &[CALL_KEY_CASE, DENIED_CASE, IMPORTED_CASE]);
}

#[tokio::test]
async fn call_identity_without_either_reference_is_inapplicable_by_name() {
    let mut subject = call_identity_subject(Defects::default());
    subject
        .capabilities
        .remove(&Capability::DispatchAttribution);
    let report = run(&subject).await;
    for name in [CALL_KEY_CASE, PIN_CASE, DENIED_CASE] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason })
                if reason.contains("dispatch_attribution") && reason.contains("run_tool_calls")),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

/// Without the group the cases are not applicable, never skipped, whatever
/// else the runner declares.
#[tokio::test]
async fn call_identity_undeclared_group_is_inapplicable_never_skipped() {
    let mut declaring_surfaces = call_identity_subject(Defects::default());
    declaring_surfaces.call_identity_group = false;
    for subject in [declaring_surfaces, FakeSubject::new(Defects::default())] {
        let report = run(&subject).await;
        for name in cases_of(&["call_identity_"]) {
            assert!(
                matches!(report.outcome(name),
                    Some(CaseOutcome::Inapplicable { reason }) if reason == "runner does not declare call_identity"),
                "{name}: {:?}",
                report.outcome(name)
            );
        }
    }
}

#[tokio::test]
async fn call_identity_omitted_key_fails_by_name() {
    let report = run(&call_identity_subject(Defects {
        call_identity_omits_key: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, CALL_KEY_CASE);
    assert!(reason.contains("carries no call_key"), "{reason}");
    // The denied call keeps the key §5 attributes to it, so leaving it out
    // fails there too.
    let reason = failed(&report, DENIED_CASE);
    assert!(reason.contains("session.read attributes"), "{reason}");
    assert!(failed(&report, IMPORTED_CASE).contains("changed original call_key"));
    assert_none_failed_but(&report, &[CALL_KEY_CASE, DENIED_CASE, IMPORTED_CASE]);
}

#[tokio::test]
async fn call_identity_another_calls_key_fails_by_name() {
    let report = run(&call_identity_subject(Defects {
        call_identity_swaps_keys: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, CALL_KEY_CASE);
    assert!(reason.contains("session.read attributes"), "{reason}");
    assert_none_failed_but(&report, &[CALL_KEY_CASE]);
}

#[tokio::test]
async fn call_identity_pin_recomputed_from_the_catalog_fails_by_name() {
    let report = run(&call_identity_subject(Defects {
        call_identity_pin_from_catalog: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, PIN_CASE);
    assert!(
        reason.contains("after the catalog changed") && reason.contains("display history"),
        "{reason}"
    );
    assert_none_failed_but(&report, &[PIN_CASE]);
}

/// On a runner serving only live events, the live tool events are what the
/// cases read, so a recomputed pin fails there.
#[tokio::test]
async fn call_identity_pin_recomputed_fails_on_live_events_alone() {
    let mut subject = call_identity_subject(Defects {
        call_identity_pin_from_catalog: true,
        ..Defects::default()
    });
    subject.capabilities.remove(&Capability::HistoryDisplay);
    let report = run(&subject).await;
    let reason = failed(&report, PIN_CASE);
    assert!(
        reason.contains("after the catalog changed") && reason.contains("live tool_"),
        "{reason}"
    );
    assert_none_failed_but(&report, &[PIN_CASE]);
}

#[tokio::test]
async fn call_identity_pin_on_a_denied_call_fails_by_name() {
    let report = run(&call_identity_subject(Defects {
        call_identity_pin_on_denied: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, DENIED_CASE);
    assert!(reason.contains("never dispatched"), "{reason}");
    assert_none_failed_but(&report, &[DENIED_CASE]);
}

/// Display history and live events are separate code paths in a runner, so
/// a key that is right on history rows and wrong on live events must still
/// fail. With the key left out of live events alone, the key case fails
/// naming the live surface, and so does the denied case, whose call has a
/// key in `session.read`.
#[tokio::test]
async fn call_identity_key_omitted_on_live_events_alone_fails_by_name() {
    let report = run(&call_identity_subject(Defects {
        call_identity_live_omits_key: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, CALL_KEY_CASE);
    assert!(
        reason.contains("the live tool_") && reason.contains("carries no call_key"),
        "{reason}"
    );
    let reason = failed(&report, DENIED_CASE);
    assert!(
        reason.contains("the live tool_finished") && reason.contains("session.read attributes"),
        "{reason}"
    );
    assert!(failed(&report, IMPORTED_CASE).contains("changed original call_key"));
    assert_none_failed_but(&report, &[CALL_KEY_CASE, DENIED_CASE, IMPORTED_CASE]);
}

/// A sibling's key on live events alone, history rows right: the key case
/// fails naming the live surface. The denied call has no sibling, so its
/// case still passes.
#[tokio::test]
async fn call_identity_another_calls_key_on_live_events_alone_fails_by_name() {
    let report = run(&call_identity_subject(Defects {
        call_identity_live_swaps_keys: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, CALL_KEY_CASE);
    assert!(
        reason.contains("the live tool_") && reason.contains("session.read attributes"),
        "{reason}"
    );
    assert_none_failed_but(&report, &[CALL_KEY_CASE]);
}

/// A pin on a denied call's live events alone, history rows right: the
/// denied case fails naming the live surface.
#[tokio::test]
async fn call_identity_pin_on_a_denied_call_on_live_events_alone_fails_by_name() {
    let report = run(&call_identity_subject(Defects {
        call_identity_live_pin_on_denied: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, DENIED_CASE);
    assert!(
        reason.contains("the live tool_finished") && reason.contains("never dispatched"),
        "{reason}"
    );
    assert_none_failed_but(&report, &[DENIED_CASE]);
}

/// A fake declaring `rich_ui_stamp`, with display history and live events
/// for the cases to read.
fn rich_ui_subject(defects: Defects) -> FakeSubject {
    let mut subject = FakeSubject::new(defects);
    subject.rich_ui_stamp_group = true;
    subject.capabilities.extend([
        Capability::HostHistory,
        Capability::HistoryDisplay,
        Capability::LiveEvents,
        Capability::SessionChange,
    ]);
    subject
}

const RICH_UI_SERVED: &str = "rich_ui_stamp_served_on_stamped_run";
const RICH_UI_UNSTAMPED: &str = "rich_ui_stamp_absent_on_unstamped_run";
const RICH_UI_OPT_IN: &str = "rich_ui_stamp_read_needs_opt_in";
const RICH_UI_CONFLICT: &str = "rich_ui_stamp_conflict_refused";
const RICH_UI_FOLLOWS: &str = "rich_ui_stamp_head_follows_last_run";
const RICH_UI_HEAD: &str = "rich_ui_stamp_head_at_cursor";

#[tokio::test]
async fn rich_ui_stamp_faithful_runner_passes_every_case() {
    let report = run(&rich_ui_subject(Defects::default())).await;
    for name in cases_of(&["rich_ui_stamp_"]) {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

/// Without the group the cases are not applicable, never skipped, whatever
/// else the runner declares.
#[tokio::test]
async fn rich_ui_stamp_undeclared_group_is_inapplicable_never_skipped() {
    let mut declaring_surfaces = rich_ui_subject(Defects::default());
    declaring_surfaces.rich_ui_stamp_group = false;
    for subject in [declaring_surfaces, FakeSubject::new(Defects::default())] {
        let report = run(&subject).await;
        for name in cases_of(&["rich_ui_stamp_"]) {
            assert!(
                matches!(report.outcome(name),
                    Some(CaseOutcome::Inapplicable { reason }) if reason == "runner does not declare rich_ui_stamp"),
                "{name}: {:?}",
                report.outcome(name)
            );
        }
    }
}

#[tokio::test]
async fn rich_ui_stamp_head_rejects_newest_step_stamp_after_apply_and_clear() {
    let report = run(&rich_ui_subject(Defects {
        rich_ui_head_from_step: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, RICH_UI_HEAD);
    for (boundary, stale) in [
        (
            "apply",
            cortexkit_role_llm_runner_conformance::rich_ui_stamp::FIXTURE_CATALOG_DIGEST,
        ),
        (
            "clear",
            cortexkit_role_llm_runner_conformance::rich_ui_stamp::CONFLICTING_CATALOG_DIGEST,
        ),
    ] {
        let (_, wrong) = reason
            .split_once(&format!(
                "after {boundary} before new words: last_run_rich_ui was "
            ))
            .expect(&reason);
        assert!(
            wrong.split_once(", expected ").unwrap().0.contains(stale),
            "{reason}"
        );
    }
    assert_none_failed_but(&report, &[RICH_UI_HEAD]);
}

#[tokio::test]
async fn rich_ui_stamp_on_a_run_whose_plan_has_none_fails_by_name() {
    let report = run(&rich_ui_subject(Defects {
        rich_ui_stamps_unstamped_run: true,
        ..Defects::default()
    }))
    .await;
    for name in [RICH_UI_UNSTAMPED, RICH_UI_FOLLOWS] {
        let reason = failed(&report, name);
        assert!(
            reason.contains("carries no stamp")
                || reason.contains("froze a plan carrying no stamp"),
            "{name}: {reason}"
        );
    }
    let reason = failed(&report, RICH_UI_HEAD);
    assert!(
        reason.contains("after clear before new words") && reason.contains("expected None"),
        "{reason}"
    );
    assert_none_failed_but(&report, &[RICH_UI_UNSTAMPED, RICH_UI_FOLLOWS, RICH_UI_HEAD]);
}

#[tokio::test]
async fn rich_ui_stamp_another_value_fails_by_name() {
    let report = run(&rich_ui_subject(Defects {
        rich_ui_wrong_value: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, RICH_UI_SERVED);
    assert!(reason.contains("1.1"), "{reason}");
    assert!(failed(&report, RICH_UI_FOLLOWS).contains("1.1"));
    let reason = failed(&report, RICH_UI_HEAD);
    assert!(reason.contains("while apply is pending"), "{reason}");
    assert_none_failed_but(&report, &[RICH_UI_SERVED, RICH_UI_FOLLOWS, RICH_UI_HEAD]);
}

#[tokio::test]
async fn rich_ui_stamp_an_unstamped_assistant_row_fails_by_name() {
    let report = run(&rich_ui_subject(Defects {
        rich_ui_skips_an_assistant_row: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, RICH_UI_SERVED);
    assert!(
        reason.contains("carries no rich_ui") && reason.contains("every assistant row"),
        "{reason}"
    );
    assert_none_failed_but(&report, &[RICH_UI_SERVED]);
}

#[tokio::test]
async fn rich_ui_stamp_on_a_user_display_row_fails_by_name() {
    let report = run(&rich_ui_subject(Defects {
        rich_ui_on_user_rows: true,
        ..Defects::default()
    }))
    .await;
    for name in [RICH_UI_SERVED, RICH_UI_FOLLOWS] {
        let reason = failed(&report, name);
        assert!(
            reason.contains("display history row of user message"),
            "{name}: {reason}"
        );
    }
    assert_none_failed_but(&report, &[RICH_UI_SERVED, RICH_UI_FOLLOWS]);
}

#[tokio::test]
async fn rich_ui_stamp_on_a_user_read_entry_fails_by_name() {
    let report = run(&rich_ui_subject(Defects {
        rich_ui_read_on_user_entry: true,
        ..Defects::default()
    }))
    .await;
    for name in [RICH_UI_SERVED, RICH_UI_FOLLOWS] {
        let reason = failed(&report, name);
        assert!(
            reason.contains("session.read entry read with include_rich_ui of user message"),
            "{name}: {reason}"
        );
    }
    assert_none_failed_but(&report, &[RICH_UI_SERVED, RICH_UI_FOLLOWS]);
}

#[tokio::test]
async fn rich_ui_stamp_served_without_the_read_opt_in_fails_by_name() {
    let report = run(&rich_ui_subject(Defects {
        rich_ui_read_without_opt_in: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, RICH_UI_OPT_IN);
    assert!(reason.contains("without include_rich_ui"), "{reason}");
    assert_none_failed_but(&report, &[RICH_UI_OPT_IN]);
}

#[tokio::test]
async fn rich_ui_stamp_omitted_from_the_head_fails_by_name() {
    let report = run(&rich_ui_subject(Defects {
        rich_ui_head_omitted: true,
        ..Defects::default()
    }))
    .await;
    for name in [RICH_UI_SERVED, RICH_UI_FOLLOWS] {
        let reason = failed(&report, name);
        assert!(
            reason.contains("omits last_run_rich_ui"),
            "{name}: {reason}"
        );
    }
    let reason = failed(&report, RICH_UI_HEAD);
    assert!(
        reason.contains("after apply before new words: last_run_rich_ui was None"),
        "{reason}"
    );
    assert_none_failed_but(&report, &[RICH_UI_SERVED, RICH_UI_FOLLOWS, RICH_UI_HEAD]);
}

#[tokio::test]
async fn rich_ui_stamp_left_over_on_the_head_fails_by_name() {
    let report = run(&rich_ui_subject(Defects {
        rich_ui_head_leftover: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, RICH_UI_FOLLOWS);
    assert!(
        reason.contains("session.head carries last_run_rich_ui")
            && reason.contains("carries no stamp"),
        "{reason}"
    );
    assert_none_failed_but(&report, &[RICH_UI_FOLLOWS]);
}

#[tokio::test]
async fn rich_ui_stamp_two_conflicting_values_accepted_fails_by_name() {
    let report = run(&rich_ui_subject(Defects {
        rich_ui_conflict_accepted: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, RICH_UI_CONFLICT);
    assert!(reason.contains("was admitted"), "{reason}");
    assert_none_failed_but(&report, &[RICH_UI_CONFLICT]);
}

const UPFRONT_PRESERVES: &str = "tool_upfront_preserves_offered_tools";

#[tokio::test]
async fn optional_tool_groups_without_declarations_are_inapplicable() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    for spec in CASES.iter().filter(|spec| {
        spec.name.starts_with("tool_routes_") || spec.name.starts_with("fork_tools_")
    }) {
        assert!(
            matches!(report.outcome(spec.name), Some(CaseOutcome::Inapplicable { reason })
            if reason == "runner does not declare tool_routes" || reason.starts_with("missing groups:")),
            "{}: {:?}",
            spec.name,
            report.outcome(spec.name)
        );
    }
}
const UPFRONT_STALE: &str = "tool_upfront_stale_refused";

fn upfront_subject(defects: Defects) -> FakeSubject {
    let mut subject = FakeSubject::new(defects);
    subject.upfront_group = true;
    subject
}

#[tokio::test]
async fn tool_upfront_faithful_runner_passes_both_cases() {
    let report = run(&upfront_subject(Defects::default())).await;
    for name in [UPFRONT_PRESERVES, UPFRONT_STALE] {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn tool_upfront_undeclared_group_is_inapplicable_by_name() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    for name in [UPFRONT_PRESERVES, UPFRONT_STALE] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason == "runner does not declare tool_upfront"),
            "{name}: {:?}",
            report.outcome(name)
        );
    }
}

#[tokio::test]
async fn tool_upfront_without_plan_sessions_is_inapplicable_by_name() {
    for without_plans in [true, false] {
        let mut subject = upfront_subject(Defects::default());
        subject.without_plans = without_plans;
        subject.upfront_plan_fixture = false;
        let report = run(&subject).await;
        for name in [UPFRONT_PRESERVES, UPFRONT_STALE] {
            assert!(
                matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("upfront_plan_fields")),
                "{name}: {:?}",
                report.outcome(name)
            );
        }
    }
}

#[tokio::test]
async fn tool_upfront_filtering_offered_tools_fails_by_name() {
    let report = run(&upfront_subject(Defects {
        upfront_filters_tools: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, UPFRONT_PRESERVES).contains("upfront changed offered tools"));
    assert_none_failed_but(&report, &[UPFRONT_PRESERVES]);
}

#[tokio::test]
async fn tool_upfront_accepting_stale_names_fails_by_name() {
    let report = run(&upfront_subject(Defects {
        upfront_accepts_stale: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, UPFRONT_STALE).contains("stale upfront admission"));
    assert_none_failed_but(&report, &[UPFRONT_STALE]);
}

const SUCCESSION_CASES: &[&str] = &[
    "sender_succession_same_payload_receipt",
    "sender_succession_changed_payload_refused",
    "sender_succession_third_sender_fresh",
    "sender_succession_predecessor_status",
];

fn assert_feature_passed(report: &SuiteReport, name: &str) {
    assert_eq!(
        report.outcome(name),
        Some(&CaseOutcome::Passed),
        "{name}: {}",
        report.render()
    );
}

fn succession_subject(defect: Option<&'static str>) -> FakeSubject {
    let mut subject = admission_subject(Defects {
        succession: defect,
        ..Defects::default()
    });
    subject.capabilities.extend([
        Capability::SenderSuccession,
        Capability::SendStatus,
        Capability::RetentionClock,
    ]);
    subject
}

#[tokio::test]
async fn sender_succession_correct_runner_passes_all_cases() {
    let report = run(&succession_subject(None)).await;
    for name in SUCCESSION_CASES {
        assert_feature_passed(&report, name);
    }
    assert_feature_passed(&report, "delivery_deadline_retry_keeps_original_expiry");
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn sender_succession_waits_for_a_pending_idle_start() {
    let report = run(&succession_subject(Some("late_idle_start"))).await;
    assert_eq!(
        report.outcome("sender_succession_changed_payload_refused"),
        Some(&CaseOutcome::Passed)
    );
    for name in SUCCESSION_CASES {
        assert_feature_passed(&report, name);
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn sender_succession_each_fault_is_rejected_by_case_name() {
    for (defect, name) in [
        ("same_fresh", SUCCESSION_CASES[0]),
        ("changed_accepted", SUCCESSION_CASES[1]),
        ("third_collides", SUCCESSION_CASES[2]),
        ("status_hidden", SUCCESSION_CASES[3]),
        (
            "deadline_compared",
            "delivery_deadline_retry_keeps_original_expiry",
        ),
        (
            "deadline_extended",
            "delivery_deadline_retry_keeps_original_expiry",
        ),
    ] {
        let report = run(&succession_subject(Some(defect))).await;
        failed(&report, name);
    }
}

#[tokio::test]
async fn sender_succession_undeclared_refusal_has_a_faulty_control() {
    for defect in [None, Some("undeclared_accepted")] {
        let mut subject = succession_subject(defect);
        subject.capabilities.remove(&Capability::SenderSuccession);
        let report = run(&subject).await;
        let name = "sender_succession_undeclared_refused";
        if defect.is_none() {
            assert_feature_passed(&report, name);
            assert_feature_passed(&report, "delivery_deadline_retry_keeps_original_expiry");
        } else {
            failed(&report, name);
        }
        for name in SUCCESSION_CASES {
            assert!(
                matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
                "{name}: {}",
                report.render()
            );
        }
    }
}

#[tokio::test]
async fn sender_succession_missing_routes_and_clock_are_inapplicable_by_name() {
    let mut subject = succession_subject(None);
    subject.head_sender_fixtures = false;
    let report = run(&subject).await;
    assert_feature_passed(&report, "delivery_deadline_retry_keeps_original_expiry");
    for name in SUCCESSION_CASES
        .iter()
        .copied()
        .chain(["sender_succession_undeclared_refused"])
    {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
            "{name}: {}",
            report.render()
        );
    }
    let clockless = succession_subject(Some("missing_clock"));
    let report = run(&clockless).await;
    assert!(
        matches!(report.outcome("delivery_deadline_retry_keeps_original_expiry"), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("clock")),
        "{}",
        report.render()
    );
}

fn read_facts_subject(defect: Option<&'static str>) -> FakeSubject {
    let mut subject = declaring(
        Capability::ReadDisplayFacts,
        Defects {
            read_display_facts: defect,
            ..Defects::default()
        },
    );
    subject.capabilities.insert(Capability::ClientMessageId);
    subject
}

#[tokio::test]
async fn host_parts_read_only_facts_validate_without_display_history() {
    for (mode, valid) in [
        ("code", true),
        ("assistant", true),
        ("stray_read_key", false),
        ("non_user_read_fact", false),
        ("code_bad_shape", false),
    ] {
        let mut subject = read_facts_subject(None);
        subject.defects.display_host = Some(mode);
        let report = run(&subject).await;
        if valid {
            assert_eq!(
                report.outcome("read_display_facts_opt_in_envelope"),
                Some(&CaseOutcome::Passed),
                "{}",
                report.render()
            );
        } else {
            let reason = failed(&report, "read_display_facts_opt_in_envelope");
            assert!(
                reason.contains("host_parts") || reason.contains("host_code"),
                "{mode}: {reason}"
            );
        }
    }
}

#[tokio::test]
async fn host_parts_synthetic_read_only_facts_accept_optional_codes() {
    for mode in ["synthetic", "synthetic_code"] {
        let mut subject = read_facts_subject(None);
        subject.defects.display_host = Some(mode);
        let report = run(&subject).await;
        assert_eq!(
            report.outcome("read_display_facts_opt_in_envelope"),
            Some(&CaseOutcome::Passed),
            "{mode}: {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn host_parts_default_read_leak_fails_by_name() {
    let mut subject = read_facts_subject(None);
    subject.defects.display_host = Some("default_fact_leak");
    let report = run(&subject).await;
    assert!(failed(&report, "read_display_facts_default_absent").contains("without opt-in"));
}

#[tokio::test]
async fn read_display_facts_completed_at_faithful_runner_passes() {
    let report = run(&read_facts_subject(None)).await;
    assert_feature_passed(&report, "read_display_facts_completed_at");
}

#[tokio::test]
async fn read_display_facts_created_at_faithful_runner_passes() {
    let report = run(&read_facts_subject(None)).await;
    assert_feature_passed(&report, "read_display_facts_created_at");
}

async fn assert_created_at_fault(defect: &'static str) {
    let report = run(&read_facts_subject(Some(defect))).await;
    let reason = failed(&report, "read_display_facts_created_at");
    assert!(reason.contains("created_at"), "{defect}: {reason}");
    assert!(report
        .render()
        .contains("FAIL read_display_facts_created_at"));
    println!("{defect}: FAIL read_display_facts_created_at: {reason}");
}

#[tokio::test]
async fn read_display_facts_created_at_written_at_substitution_fails_by_name() {
    assert_created_at_fault("creation_from_written").await;
}

#[tokio::test]
async fn read_display_facts_created_at_omission_fails_by_name() {
    assert_created_at_fault("creation_missing").await;
}

#[tokio::test]
async fn read_display_facts_created_at_completed_at_substitution_fails_by_name() {
    assert_created_at_fault("creation_from_completed").await;
}

#[tokio::test]
async fn read_display_facts_created_at_missing_hook_is_inapplicable_by_name() {
    let report = run(&read_facts_subject(Some("creation_missing_hook"))).await;
    match report.outcome("read_display_facts_created_at") {
        Some(CaseOutcome::Inapplicable { reason }) => {
            assert!(reason.contains("seed_host_created_at"), "{reason}");
        }
        other => panic!("expected inapplicable, got {other:?}\n{}", report.render()),
    }
    assert_feature_passed(&report, "read_display_facts_opt_in_envelope");
}

#[tokio::test]
async fn read_display_facts_completed_at_faults_fail_by_case_name() {
    for defect in ["completion_missing", "completion_on_user"] {
        let report = run(&read_facts_subject(Some(defect))).await;
        let reason = failed(&report, "read_display_facts_completed_at");
        assert!(reason.contains("completed_at"), "{defect}: {reason}");
        assert!(report
            .render()
            .contains("FAIL read_display_facts_completed_at"));
    }
}

#[tokio::test]
async fn read_display_facts_completed_at_missing_host_finish_is_inapplicable_by_name() {
    let report = run(&read_facts_subject(Some("completion_missing_hook"))).await;
    assert!(
        matches!(
            report.outcome("read_display_facts_completed_at"),
            Some(CaseOutcome::Inapplicable { .. })
        ),
        "{}",
        report.render()
    );
    assert_feature_passed(&report, "read_display_facts_opt_in_envelope");
}

#[tokio::test]
async fn read_display_facts_correct_runner_passes_and_faults_fail_by_name() {
    for (defect, red) in [
        (None, None),
        (Some("missing"), Some("read_display_facts_opt_in_envelope")),
        (
            Some("wrong_times"),
            Some("read_display_facts_opt_in_envelope"),
        ),
        (
            Some("body_changed"),
            Some("read_display_facts_opt_in_envelope"),
        ),
        (
            Some("default_leak"),
            Some("read_display_facts_default_absent"),
        ),
    ] {
        let report = run(&read_facts_subject(defect)).await;
        if let Some(name) = red {
            failed(&report, name);
        } else {
            assert_feature_passed(&report, "read_display_facts_opt_in_envelope");
            assert_feature_passed(&report, "read_display_facts_default_absent");
            assert_none_failed_but(&report, &[]);
        }
    }
}

#[tokio::test]
async fn read_display_facts_undeclared_refusal_has_a_faulty_control() {
    for defect in [None, Some("undeclared_accepted")] {
        let mut subject = read_facts_subject(defect);
        subject.capabilities.remove(&Capability::ReadDisplayFacts);
        let report = run(&subject).await;
        let name = "read_display_facts_undeclared_refused";
        if defect.is_none() {
            assert_feature_passed(&report, name);
        } else {
            failed(&report, name);
        }
        for name in [
            "read_display_facts_opt_in_envelope",
            "read_display_facts_default_absent",
        ] {
            assert!(
                matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
                "{name}: {}",
                report.render()
            );
        }
    }
}

#[tokio::test]
async fn read_display_facts_missing_metadata_hook_is_inapplicable_by_name() {
    let report = run(&read_facts_subject(Some("missing_hook"))).await;
    for name in [
        "read_display_facts_opt_in_envelope",
        "read_display_facts_default_absent",
    ] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
            "{name}: {}",
            report.render()
        );
    }
}

const DISPLAY_REASONING_FACT_CASES: &[&str] = &[
    "read_display_facts_display_reasoning_opt_in",
    "read_display_facts_display_reasoning_reply_only",
    "read_display_facts_display_reasoning_non_empty",
    "read_display_facts_display_reasoning_part_key",
    "read_display_facts_display_reasoning_unique_part",
    "read_display_facts_display_reasoning_before_order",
    "read_display_facts_display_reasoning_before_bound",
    "read_display_facts_display_reasoning_projection",
    "read_display_facts_display_reasoning_identity",
];

fn display_reasoning_subject(defect: Option<&'static str>, gemini: bool) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        display_reasoning: defect,
        display_gemini_steps_profile: gemini,
        ..Defects::default()
    });
    subject.capabilities.extend([
        Capability::ReadDisplayFacts,
        Capability::ClientMessageId,
        Capability::HostHistory,
        Capability::HistoryDisplay,
    ]);
    subject
}

#[test]
fn old_thinking_case_names_are_gone_from_case_registry() {
    assert!(!CASES
        .iter()
        .any(|spec| spec.name.starts_with("read_display_facts_thinking_")));
    for name in DISPLAY_REASONING_FACT_CASES {
        assert!(
            CASES.iter().any(|spec| spec.name == *name),
            "{name} missing"
        );
    }
}

#[tokio::test]
async fn display_reasoning_fact_faithful_gemini_runner_passes_all_cases() {
    let report = run(&display_reasoning_subject(Some("ok"), true)).await;
    for name in DISPLAY_REASONING_FACT_CASES {
        assert_feature_passed(&report, name);
    }
    for name in [
        "display_row_is_the_profile_projection",
        "read_display_facts_opt_in_envelope",
        "read_display_facts_default_absent",
    ] {
        assert_feature_passed(&report, name);
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn display_reasoning_fact_faithful_anthropic_runner_passes_all_cases() {
    // A runner of another shape (anthropic-messages) may also serve the fact.
    let report = run(&display_reasoning_subject(Some("ok"), false)).await;
    for name in DISPLAY_REASONING_FACT_CASES {
        assert_feature_passed(&report, name);
    }
    for name in [
        "display_row_is_the_profile_projection",
        "read_display_facts_opt_in_envelope",
        "read_display_facts_default_absent",
    ] {
        assert_feature_passed(&report, name);
    }
    assert_none_failed_but(&report, &[]);
}

/// `part_orders` is a display fact of its own (§4.2), so a plain read lacks it
/// whether or not the runner serves `display_reasoning`.
#[tokio::test]
async fn part_orders_on_opted_in_reads_only_is_no_changed_identity() {
    let identity = "read_display_facts_display_reasoning_identity";
    for (blocks, passes) in [(Some("ok"), true), (None, false)] {
        let mut subject = display_reasoning_subject(blocks, false);
        subject.defects.part_orders = Some("served");
        let report = run(&subject).await;
        assert_none_failed_but(&report, &[]);
        if passes {
            assert_feature_passed(&report, identity);
        } else {
            assert!(
                matches!(
                    report.outcome(identity),
                    Some(CaseOutcome::Inapplicable { .. })
                ),
                "{}",
                report.render()
            );
        }
        assert_feature_passed(&report, "read_display_facts_default_absent");
    }
}

#[tokio::test]
async fn part_orders_on_a_default_read_fail_by_name() {
    let mut subject = display_reasoning_subject(None, false);
    subject.defects.part_orders = Some("default_leak");
    let report = run(&subject).await;
    assert!(
        matches!(
            report.outcome("read_display_facts_default_absent"),
            Some(CaseOutcome::Failed { .. })
        ),
        "{}",
        report.render()
    );
    // The plain read has a member then that the opted-in one is compared without.
    assert_none_failed_but(
        &report,
        &[
            "read_display_facts_default_absent",
            "read_display_facts_opt_in_envelope",
        ],
    );
}

#[tokio::test]
async fn display_reasoning_fact_runner_serving_none_passes_opt_in_and_reply_only() {
    let mut subject = display_reasoning_subject(None, true);
    subject.defects.display_reasoning = None;
    let report = run(&subject).await;
    assert_feature_passed(&report, "read_display_facts_display_reasoning_opt_in");
    assert_feature_passed(&report, "read_display_facts_display_reasoning_reply_only");
    assert_none_failed_but(&report, &[]);
}

async fn assert_display_reasoning_fault(
    defect: &'static str,
    gemini: bool,
    case: &'static str,
    says: &str,
) {
    let report = run(&display_reasoning_subject(Some(defect), gemini)).await;
    let reason = failed(&report, case);
    assert!(reason.contains(says), "{defect}: {reason}");
    assert!(
        report.render().contains(&format!("FAIL {case}")),
        "{defect}: {}",
        report.render()
    );
}

#[tokio::test]
async fn display_reasoning_default_read_leak_fails_opt_in_by_name() {
    assert_display_reasoning_fault(
        "default_leak",
        true,
        "read_display_facts_display_reasoning_opt_in",
        "without include_display_facts",
    )
    .await;
}

#[tokio::test]
async fn display_reasoning_on_non_reply_fails_reply_only_by_name() {
    assert_display_reasoning_fault(
        "on_user",
        true,
        "read_display_facts_display_reasoning_reply_only",
        "only a reply",
    )
    .await;
}

#[tokio::test]
async fn display_reasoning_empty_text_fails_non_empty_by_name() {
    assert_display_reasoning_fault(
        "empty_text",
        false,
        "read_display_facts_display_reasoning_non_empty",
        "empty",
    )
    .await;
}

#[tokio::test]
async fn display_reasoning_stored_part_key_fails_part_key_by_name() {
    assert_display_reasoning_fault(
        "stored_part_key",
        true,
        "read_display_facts_display_reasoning_part_key",
        "stored part key",
    )
    .await;
}

#[tokio::test]
async fn display_reasoning_duplicate_part_fails_unique_part_by_name() {
    assert_display_reasoning_fault(
        "duplicate_part",
        false,
        "read_display_facts_display_reasoning_unique_part",
        "repeats part key",
    )
    .await;
}

#[tokio::test]
async fn display_reasoning_before_falling_fails_before_order_by_name() {
    assert_display_reasoning_fault(
        "before_falling",
        false,
        "read_display_facts_display_reasoning_before_order",
        "before falls",
    )
    .await;
}

#[tokio::test]
async fn display_reasoning_before_past_end_fails_before_bound_by_name() {
    assert_display_reasoning_fault(
        "before_past_end",
        true,
        "read_display_facts_display_reasoning_before_bound",
        "past the",
    )
    .await;
}

#[tokio::test]
async fn display_reasoning_misplaced_block_fails_projection_by_name() {
    assert_display_reasoning_fault(
        "misplaced_block",
        true,
        "read_display_facts_display_reasoning_projection",
        "gemini-steps's projection",
    )
    .await;
}

#[tokio::test]
async fn display_reasoning_changed_message_fails_identity_by_name() {
    assert_display_reasoning_fault(
        "identity_changed",
        false,
        "read_display_facts_display_reasoning_identity",
        "display_reasoning changed served message",
    )
    .await;
}

#[tokio::test]
async fn display_reasoning_texts_count_max_bytes_and_whole_member_is_omitted() {
    use cortexkit_role_llm_runner::{
        ops,
        read::{ReadMessage, ReadPage},
        run::RunState,
        send::SendReply,
    };
    use cortexkit_role_llm_runner_conformance::{
        harness::Harness, LlmRunnerSubject, Reply, RunnerRoute, Script, ScriptedPart, ScriptedTurn,
    };
    use serde_json::{json, Value};

    async fn read_page(route: &fake::FakeRoute, params: Value) -> ReadPage {
        let Reply::Response(body) = route.request(ops::SESSION_READ, params).await.unwrap() else {
            panic!("session.read was refused");
        };
        serde_json::from_value(body).unwrap()
    }

    // Anthropic shape with two separate left-out blocks so partial omission
    // would be visible as a list of length 1.
    let subject = display_reasoning_subject(Some("ok"), false);
    let root = tempfile::tempdir().unwrap();
    let handle = subject.spawn(root.path()).await.unwrap();
    let session = "cf-display-reasoning-maxbytes";
    subject
        .install_script(
            session,
            Script {
                turns: vec![ScriptedTurn::new(vec![
                    ScriptedPart::Reasoning("a".repeat(3_000)),
                    ScriptedPart::Reasoning("b".repeat(3_000)),
                    ScriptedPart::Text("An invented short answer.".into()),
                ])],
            },
        )
        .await
        .unwrap();
    let route = subject
        .session_route(&handle, session, &subject.owner_stamp())
        .await
        .unwrap();
    let mut send = Value::Object(subject.send_fields(session, true));
    send["prompt"] = json!("short question");
    send["send_id"] = json!("display-reasoning-max-bytes-send");
    let reply = route.request(ops::SESSION_SEND, send).await.unwrap();
    let Reply::Response(body) = reply else {
        panic!("send was refused: {reply:?}");
    };
    let _: SendReply = serde_json::from_value(body).unwrap();
    for _ in 0..200 {
        let Reply::Response(head) = route.request(ops::SESSION_HEAD, json!({})).await.unwrap()
        else {
            panic!("session.head was refused");
        };
        if head["last_run_state"]["state"]
            .as_str()
            .is_some_and(|state| RunState::parse(state).is_terminal())
        {
            break;
        }
        subject.pause().await;
    }

    let plain = read_page(
        &route,
        json!({"from_ordinal": 0, "limit": 10, "max_bytes": 1_000_000}),
    )
    .await;
    let plain_model: &ReadMessage = plain
        .messages
        .iter()
        .find(|m| m.role.as_deref() == Some("assistant"))
        .expect("an assistant entry");
    assert!(plain_model.display_reasoning.is_empty());
    let model_ordinal = plain_model.ordinal;

    let decorated = read_page(
        &route,
        json!({"from_ordinal": 0, "limit": 10, "max_bytes": 1_000_000, "include_display_facts": true}),
    )
    .await;
    let full_blocks = &decorated
        .messages
        .iter()
        .find(|m| m.role.as_deref() == Some("assistant"))
        .expect("assistant in opted-in read")
        .display_reasoning;
    assert_eq!(full_blocks.len(), 2, "two separate reasoning blocks served");
    let total_texts: u64 = full_blocks.iter().map(|b| b.text.len() as u64).sum();
    assert_eq!(total_texts, 6_000);

    // Whole-member rule: on single-entry pages across every cap, the member is
    // either all blocks or absent, never a partial subset.
    let mut saw_omitted = false;
    let mut saw_full = false;
    for cap in (0_u64..12_000).step_by(37) {
        let page = read_page(
            &route,
            json!({
                "from_ordinal": model_ordinal, "limit": 5,
                "max_bytes": cap, "include_display_facts": true
            }),
        )
        .await;
        if page.messages.is_empty() {
            continue;
        }
        let len = page.messages[0].display_reasoning.len();
        assert!(
            len == 0 || len == full_blocks.len(),
            "partial display_reasoning list of {len} blocks at cap {cap}"
        );
        saw_omitted |= len == 0;
        saw_full |= len == full_blocks.len();
        assert_eq!(page.messages[0].message, plain_model.message);
    }
    assert!(
        saw_omitted && saw_full,
        "sweep saw omitted={saw_omitted}, full={saw_full}"
    );
}

fn routed_accounts_subject(defects: Defects) -> FakeSubject {
    let mut subject = FakeSubject::new(defects);
    subject.capabilities.insert(Capability::RoutedAccounts);
    subject.fork_peer_errors = false;
    subject
}

fn spending_placement_subject(defects: Defects) -> FakeSubject {
    let mut subject = routed_accounts_subject(defects);
    subject.fork_peer_errors = true;
    subject
}

#[tokio::test]
async fn spending_placement_fresh_send_rejects_lost_cause_by_name() {
    let name = "spending_placement_fresh_send";
    let good = run_only(&spending_placement_subject(Defects::default()), name).await;
    assert_eq!(
        good.outcome(name),
        Some(&CaseOutcome::Passed),
        "{}",
        good.render()
    );
    let broken = run_only(
        &spending_placement_subject(Defects {
            spending_placement_fresh_loses_cause: true,
            ..Defects::default()
        }),
        name,
    )
    .await;
    assert!(
        matches!(broken.outcome(name), Some(CaseOutcome::Failed {reason})
        if reason.contains("spending placement cause")),
        "{}",
        broken.render()
    );
}

#[tokio::test]
async fn spending_placement_resumed_run_rejects_waiting_by_name() {
    let name = "spending_placement_resumed_run";
    let good = run_only(&spending_placement_subject(Defects::default()), name).await;
    assert_eq!(
        good.outcome(name),
        Some(&CaseOutcome::Passed),
        "{}",
        good.render()
    );
    let broken = run_only(
        &spending_placement_subject(Defects {
            spending_placement_resumed_waits: true,
            ..Defects::default()
        }),
        name,
    )
    .await;
    assert!(
        matches!(broken.outcome(name), Some(CaseOutcome::Failed {reason})
        if reason.contains("run kept waiting in paused")),
        "{}",
        broken.render()
    );
}

#[tokio::test]
async fn spending_placement_resumed_run_requires_the_actual_open_capability() {
    let name = "spending_placement_resumed_run";
    for (open, expected) in [
        ("old_adapter", "request_on_route"),
        ("unmarked", "account-final-on-resume/v1"),
    ] {
        let report = run_only(
            &spending_placement_subject(Defects {
                spending_placement_route_open: Some(open),
                ..Defects::default()
            }),
            name,
        )
        .await;
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable {reason})
            if reason.contains(expected)),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn role_describe_serves_checks_pass_and_reject_their_faults_by_name() {
    let cases = [
        (
            "role_describe_serves_opt_in",
            "unrequested",
            "without an opt-in",
        ),
        (
            "role_describe_serves_list",
            "invalid",
            "serves_invalid_login",
        ),
        (
            "role_describe_serves_generation",
            "unstable",
            "without changing generation",
        ),
        (
            "role_describe_serves_list",
            "absent_beside_a_list",
            "serves_invalid_absent",
        ),
        (
            "role_describe_serves_generation",
            "absent_once",
            "with one list and not with the other",
        ),
        (
            "role_describe_serves_generation",
            "absent_same_generation",
            "without changing generation",
        ),
    ];
    let subject = |serves_describe| {
        let mut subject = FakeSubject::new(Defects {
            serves_describe,
            ..Defects::default()
        });
        subject.capabilities.insert(Capability::Serves);
        subject
    };
    let report = run(&subject(None)).await;
    for (name, fault, reason) in cases {
        assert_eq!(report.outcome(name), Some(&CaseOutcome::Passed), "{name}");
        let defective = run(&subject(Some(fault))).await;
        assert!(failed(&defective, name).contains(reason), "{name}");
    }
    let with_absent = run(&subject(Some("absent"))).await;
    for (name, ..) in cases {
        assert_eq!(
            with_absent.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}"
        );
    }
    let unsupported = run(&subject(Some("unsupported"))).await;
    assert!(matches!(unsupported.outcome("role_describe_serves_list"),
        Some(CaseOutcome::Inapplicable {reason}) if reason.contains("serves_harnesses")));
}

#[tokio::test]
async fn routed_accounts_each_listed_method_admits() {
    let report = run(&routed_accounts_subject(Defects::default())).await;
    for name in cases_of(&["routed_accounts_"]) {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn routed_accounts_missing_account_for_fails_by_name() {
    for method in ["apikey", "oauth"] {
        let report = run(&routed_accounts_subject(Defects {
            routed_accounts_no_call: Some(method),
            ..Defects::default()
        }))
        .await;
        let name = "routed_accounts_account_for";
        let reason = failed(&report, name);
        println!("{name}: {reason}");
        assert!(
            reason.contains(&format!("listed method {method} sent no route.account_for")),
            "{reason}"
        );
        assert_none_failed_but(&report, &[name]);
    }
}

#[tokio::test]
async fn routed_accounts_missing_follows_account_choice_fails_by_name() {
    for declaration in [None, Some(false)] {
        let mut subject = routed_accounts_subject(Defects::default());
        subject.follows_account_choice = declaration;
        let report = run(&subject).await;
        let name = "routed_accounts_follows_account_choice";
        let reason = failed(&report, name);
        println!("{name}: {reason}");
        assert!(reason.contains("follows_account_choice: true"), "{reason}");
        assert_none_failed_but(&report, &[name]);
    }
}

#[tokio::test]
async fn routed_accounts_required_hooks_fail_by_name() {
    for (hook, case) in [
        (
            "routing_runner_declaration",
            "routed_accounts_follows_account_choice",
        ),
        ("routed_account_fixture", "routed_accounts_account_for"),
        ("install_routing_peer", "routed_accounts_account_for"),
    ] {
        let mut subject = routed_accounts_subject(Defects::default());
        subject.missing_routing_hook = Some(hook);
        let report = run(&subject).await;
        assert!(failed(&report, case).contains(hook));
        assert_none_failed_but(&report, &[case]);
    }
}

#[tokio::test]
async fn routed_accounts_undeclared_skips_cases_by_name() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    for name in cases_of(&["routed_accounts_"]) {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Skipped { missing }) if missing.contains(&Capability::RoutedAccounts)),
            "{name}: {:?}",
            report.outcome(name)
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn model_fallback_facts_agree_without_a_shared_profile_or_host_parts() {
    for no_profile in [false, true] {
        let report = run(&displaying(Defects {
            model_fallback: Some("valid"),
            display_no_profile: no_profile,
            ..Defects::default()
        }))
        .await;
        assert_eq!(
            report.outcome("model_fallback_agrees_with_display_rows"),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
        assert_eq!(
            report.outcome("read_display_facts_opt_in_envelope"),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
        assert_eq!(
            report.outcome("read_display_facts_default_absent"),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
        if !no_profile {
            assert_eq!(
                report.outcome("display_row_is_the_profile_projection"),
                Some(&CaseOutcome::Passed),
                "{}",
                report.render()
            );
        }
    }
}

#[tokio::test]
async fn model_fallback_reason_without_category_agrees_with_display_rows() {
    let report = run(&displaying(Defects {
        model_fallback: Some("reason_without_category"),
        ..Defects::default()
    }))
    .await;
    for name in [
        "model_fallback_agrees_with_display_rows",
        "display_row_is_the_profile_projection",
        "read_display_facts_opt_in_envelope",
    ] {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn model_fallback_invalid_category_fails_by_name() {
    for mode in ["empty_category", "bad_category"] {
        let report = run(&displaying(Defects {
            model_fallback: Some(mode),
            ..Defects::default()
        }))
        .await;
        for name in [
            "model_fallback_agrees_with_display_rows",
            "display_row_is_the_profile_projection",
            "read_display_facts_opt_in_envelope",
        ] {
            let reason = failed(&report, name);
            assert!(
                reason.contains("model_fallback.category"),
                "{mode}: {name}: {reason}"
            );
        }
    }
}

#[tokio::test]
async fn model_fallback_mismatches_fail_agreement_by_name() {
    for mode in ["read_only", "display_only", "mismatch"] {
        let report = run(&displaying(Defects {
            model_fallback: Some(mode),
            ..Defects::default()
        }))
        .await;
        assert!(
            failed(&report, "model_fallback_agrees_with_display_rows").contains("model_fallback"),
            "{mode}"
        );
    }
}

#[tokio::test]
async fn model_fallback_invalid_role_and_equal_ids_fail_by_name() {
    for mode in ["user", "equal"] {
        let report = run(&displaying(Defects {
            model_fallback: Some(mode),
            ..Defects::default()
        }))
        .await;
        for name in [
            "model_fallback_agrees_with_display_rows",
            "display_row_is_the_profile_projection",
            "read_display_facts_opt_in_envelope",
        ] {
            assert!(
                failed(&report, name).contains("model_fallback"),
                "{mode}: {name}"
            );
        }
    }
}

#[tokio::test]
async fn model_fallback_default_leak_fails_by_name() {
    let report = run(&displaying(Defects {
        model_fallback: Some("default_leak"),
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, "read_display_facts_default_absent").contains("without opt-in"));
}

#[tokio::test]
async fn model_fallback_agreement_is_inapplicable_without_facts_or_counterpart() {
    let mut subject = displaying(Defects::default());
    subject.capabilities.insert(Capability::ReadDisplayFacts);
    let report = run(&subject).await;
    assert!(
        matches!(report.outcome("model_fallback_agrees_with_display_rows"), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("neither form"))
    );
    subject.defects.model_fallback = Some("valid");
    subject.capabilities.remove(&Capability::HistoryDisplay);
    let report = run(&subject).await;
    assert!(matches!(
        report.outcome("model_fallback_agrees_with_display_rows"),
        Some(CaseOutcome::Inapplicable { .. })
    ));
}

#[tokio::test]
async fn reply_model_absent_passes_without_being_inapplicable() {
    let mut subject = displaying(Defects::default());
    subject.capabilities.insert(Capability::ReadDisplayFacts);
    let report = run(&subject).await;
    for name in [
        "read_display_facts_opt_in_envelope",
        "read_display_facts_default_absent",
        "display_row_is_the_profile_projection",
    ] {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn reply_model_served_passes_read_and_display_cases_with_or_without_profile() {
    for no_profile in [false, true] {
        let report = run(&displaying(Defects {
            reply_model: Some("valid"),
            display_no_profile: no_profile,
            ..Defects::default()
        }))
        .await;
        for name in [
            "read_display_facts_opt_in_envelope",
            "read_display_facts_default_absent",
        ] {
            assert_eq!(
                report.outcome(name),
                Some(&CaseOutcome::Passed),
                "{name}\n{}",
                report.render()
            );
        }
        if !no_profile {
            assert_eq!(
                report.outcome("display_row_is_the_profile_projection"),
                Some(&CaseOutcome::Passed),
                "{}",
                report.render()
            );
        }
        assert_none_failed_but(&report, &[]);
    }
}

#[tokio::test]
async fn reply_model_on_a_user_entry_fails_cases_by_name() {
    let report = run(&displaying(Defects {
        reply_model: Some("user"),
        ..Defects::default()
    }))
    .await;
    for name in [
        "read_display_facts_opt_in_envelope",
        "display_row_is_the_profile_projection",
    ] {
        assert!(failed(&report, name).contains("reply_model"), "{name}");
    }
    assert_eq!(
        report.outcome("read_display_facts_default_absent"),
        Some(&CaseOutcome::Passed)
    );
}

#[tokio::test]
async fn reply_model_invalid_model_or_provider_is_refused_by_name() {
    for (mode, detail) in [
        ("empty_model", "reply_model.model"),
        ("bad_provider", "reply_model.provider"),
    ] {
        let report = run(&displaying(Defects {
            reply_model: Some(mode),
            ..Defects::default()
        }))
        .await;
        assert!(
            failed(&report, "read_display_facts_opt_in_envelope").contains(detail),
            "{mode}: {}",
            report.render()
        );
        assert_eq!(
            report.outcome("read_display_facts_default_absent"),
            Some(&CaseOutcome::Passed),
            "{mode}"
        );
    }
}

#[tokio::test]
async fn reply_model_default_leak_fails_by_name() {
    let report = run(&displaying(Defects {
        reply_model: Some("default_leak"),
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, "read_display_facts_default_absent").contains("without opt-in"));
    assert!(failed(&report, "read_display_facts_opt_in_envelope")
        .contains("opt-in changed other envelope members"));
}

const LIVE_ID_CASE: &str = "read_display_facts_live_id";
const JOINED_SENDS_CASE: &str = "read_display_facts_joined_sends";
const JOINED_ROWS_CASE: &str = "read_display_facts_live_id_and_joined_sends_on_rows";

fn joining(mode: Option<&'static str>) -> FakeSubject {
    let mut subject = displaying(Defects {
        joined_sends: mode,
        declare_message_senders: true,
        ..Defects::default()
    });
    subject
        .capabilities
        .extend([Capability::ReadDisplayFacts, Capability::LiveIds]);
    subject
}

#[tokio::test]
async fn joined_sends_and_live_id_absent_or_right_pass_every_case() {
    for mode in [None, Some("valid")] {
        for profile in ["anthropic", "pi", "opencode-v2", "gemini-steps"] {
            let mut subject = joining(mode);
            subject.defects.display_pi_profile = profile == "pi";
            subject.defects.display_opencode_v2_profile = profile == "opencode-v2";
            subject.defects.display_gemini_steps_profile = profile == "gemini-steps";
            let report = run(&subject).await;
            for name in [
                LIVE_ID_CASE,
                JOINED_SENDS_CASE,
                JOINED_ROWS_CASE,
                "read_display_facts_opt_in_envelope",
                "read_display_facts_default_absent",
                "display_row_is_the_profile_projection",
            ] {
                assert_feature_passed(&report, name);
            }
            // The fake's bodies of the other profiles don't keep every scripted
            // tool argument, which unrelated display cases need.
            if profile == "anthropic" {
                assert_none_failed_but(&report, &[]);
            }
        }
    }
}

#[tokio::test]
async fn joined_sends_and_live_id_absent_need_neither_group() {
    let mut subject = displaying(Defects::default());
    subject.capabilities.insert(Capability::ReadDisplayFacts);
    let report = run(&subject).await;
    for name in [LIVE_ID_CASE, JOINED_SENDS_CASE, JOINED_ROWS_CASE] {
        assert_feature_passed(&report, name);
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn joined_sends_and_live_id_faults_fail_exactly_their_case() {
    for (mode, case, says) in [
        ("live_id_bad_form", LIVE_ID_CASE, "0x21"),
        ("live_id_is_mid", LIVE_ID_CASE, "is the mid of a stored"),
        ("live_id_repeated", LIVE_ID_CASE, "carry the same live_id"),
        ("live_id_lost_later", LIVE_ID_CASE, "lost or changed"),
        ("overlap", JOINED_SENDS_CASE, "must not overlap"),
        ("one_item", JOINED_SENDS_CASE, "at least two items"),
        ("past_text", JOINED_SENDS_CASE, "past the text"),
        ("not_user", JOINED_SENDS_CASE, "only on a user entry"),
        ("names_no_send", JOINED_SENDS_CASE, "must name one"),
        ("row_drops_live_id", JOINED_ROWS_CASE, "live_id of"),
        (
            "row_drops_joined_sends",
            JOINED_ROWS_CASE,
            "joined_sends of",
        ),
        ("row_other_range", JOINED_ROWS_CASE, "joined_sends of"),
        ("row_other_text", JOINED_ROWS_CASE, "doesn't hold the words"),
        ("raw_history_leak", JOINED_ROWS_CASE, "raw session.history"),
        (
            "default_leak",
            "read_display_facts_default_absent",
            "without opt-in",
        ),
    ] {
        let report = run(&joining(Some(mode))).await;
        let reason = failed(&report, case);
        assert!(reason.contains(says), "{mode}: {reason}");
        assert_none_failed_but(&report, &[case]);
    }
}

#[tokio::test]
async fn joined_sends_and_live_id_undeclared_fail_exactly_their_case() {
    // These two modes serve right facts, but only in the session of one case.
    let mut subject = joining(Some("live_id_undeclared"));
    subject.capabilities.remove(&Capability::LiveIds);
    let report = run(&subject).await;
    assert!(failed(&report, LIVE_ID_CASE).contains("does not declare live_ids"));
    assert_none_failed_but(&report, &[LIVE_ID_CASE]);

    let mut subject = joining(Some("joined_undeclared"));
    subject.defects.declare_message_senders = false;
    let report = run(&subject).await;
    assert!(failed(&report, JOINED_SENDS_CASE).contains("does not declare message_senders"));
    assert_none_failed_but(&report, &[JOINED_SENDS_CASE]);
}

#[tokio::test]
async fn joined_sends_without_a_shared_profile_are_inapplicable_by_name() {
    let mut subject = joining(Some("valid"));
    subject.defects.display_no_profile = true;
    let report = run(&subject).await;
    assert!(
        matches!(report.outcome(JOINED_SENDS_CASE),
            Some(CaseOutcome::Inapplicable { reason }) if reason.contains("serializer profile")),
        "{}",
        report.render()
    );
    assert_feature_passed(&report, JOINED_ROWS_CASE);
    assert_none_failed_but(&report, &[]);
}

const TOOL_RESULT_CUT_CASES: &[&str] = &[
    "tool_result_cut_over_bytes",
    "tool_result_cut_note_starts_its_line",
    "tool_result_cut_over_lines",
    "tool_result_cut_error_keeps_code",
    "tool_result_cut_refusal",
];

/// A fake that declares the runner's cut and serves display rows, so the cut
/// cases also check the display tool result's `cut` member.
fn cutting(defects: Defects) -> FakeSubject {
    let mut subject = displaying(defects);
    subject.capabilities.insert(Capability::ToolResultCut);
    subject
}

#[tokio::test]
async fn tool_result_cut_cases_accept_a_cutting_runner() {
    let report = run(&cutting(Defects::default())).await;
    for case in TOOL_RESULT_CUT_CASES {
        assert_eq!(
            report.outcome(case),
            Some(&CaseOutcome::Passed),
            "{case}: {}",
            report.render()
        );
    }
    assert_eq!(
        report.outcome("tool_result_too_large_not_repeated"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    assert!(
        matches!(
            report.outcome("tool_result_too_large_is_error"),
            Some(CaseOutcome::Inapplicable { .. })
        ),
        "a runner that cuts never emits tool_result_too_large: {}",
        report.render()
    );
}

#[tokio::test]
async fn tool_result_cut_cases_are_skipped_for_a_discarding_runner() {
    let report = run(&displaying(Defects::default())).await;
    for case in TOOL_RESULT_CUT_CASES {
        assert!(
            matches!(report.outcome(case), Some(CaseOutcome::Skipped { missing })
                if missing == &vec![Capability::ToolResultCut]),
            "{case}: {}",
            report.render()
        );
    }
    assert_eq!(
        report.outcome("tool_result_too_large_is_error"),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn tool_result_cut_faulty_runners_fail_by_case_name() {
    for (defects, case, expected) in [
        (
            Defects {
                cut_without_note: true,
                ..Defects::default()
            },
            "tool_result_cut_over_bytes",
            "doesn't end with exactly the note",
        ),
        (
            Defects {
                cut_lines_omitted_off: true,
                ..Defects::default()
            },
            "tool_result_cut_over_lines",
            "recorded lines_omitted 2",
        ),
        (
            Defects {
                cut_error_loses_code: true,
                ..Defects::default()
            },
            "tool_result_cut_error_keeps_code",
            "must stay an error with its own code scripted_failure",
        ),
        (
            Defects {
                cut_refusal_note_inline: true,
                ..Defects::default()
            },
            "tool_result_cut_refusal",
            "puts the note after",
        ),
        (
            Defects {
                cut_note_part_without_line_break: true,
                ..Defects::default()
            },
            "tool_result_cut_note_starts_its_line",
            "the stored note part is \"[The runner cut this result: 0 more lines (1 byte) were left out.]\"",
        ),
        (
            Defects {
                cut_display_missing: true,
                ..Defects::default()
            },
            "tool_result_cut_over_lines",
            "cut member is None",
        ),
    ] {
        let report = run(&cutting(defects)).await;
        let reason = failed(&report, case);
        assert!(reason.contains(expected), "{case}: {reason}");
        assert!(
            report.render().contains(&format!("FAIL {case}")),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn tool_result_cut_note_part_case_is_inapplicable_without_the_note_part() {
    let report = run(&cutting(Defects {
        cut_note_part_unreported: true,
        ..Defects::default()
    }))
    .await;
    assert!(
        matches!(
            report.outcome("tool_result_cut_note_starts_its_line"),
            Some(CaseOutcome::Inapplicable { reason }) if reason.contains("with_note_part")
        ),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn tool_result_cut_error_case_is_inapplicable_without_scripted_error_replies() {
    let report = run(&cutting(Defects {
        error_result_unscriptable: true,
        ..Defects::default()
    }))
    .await;
    assert!(
        matches!(
            report.outcome("tool_result_cut_error_keeps_code"),
            Some(CaseOutcome::Inapplicable { reason }) if reason.contains("can't script")
        ),
        "{}",
        report.render()
    );
}

const TOOL_RESULT_HOST_LIMIT_CASES: &[&str] = &[
    "tool_result_cut_host_legacy_error",
    "tool_result_cut_host_refusal_rendered",
];

/// A fake that also cuts failed results to Claude Code's limit for them.
fn host_limited(defects: Defects) -> FakeSubject {
    let mut subject = cutting(defects);
    subject.capabilities.insert(Capability::ToolResultHostLimit);
    subject
}

#[tokio::test]
async fn tool_result_host_limit_cases_accept_a_host_limited_runner() {
    // A runner that renders refusals for its host, and one that hands the
    // host the plain message.
    for defects in [
        Defects::default(),
        Defects {
            host_refusal_plain: true,
            ..Defects::default()
        },
    ] {
        let report = run(&host_limited(defects)).await;
        for case in TOOL_RESULT_HOST_LIMIT_CASES
            .iter()
            .chain(TOOL_RESULT_CUT_CASES)
            .filter(|case| **case != "tool_result_cut_refusal")
        {
            assert_eq!(
                report.outcome(case),
                Some(&CaseOutcome::Passed),
                "{case}: {}",
                report.render()
            );
        }
        assert!(
            matches!(
                report.outcome("tool_result_cut_refusal"),
                Some(CaseOutcome::Inapplicable { reason })
                    if reason.contains("tool_result_cut_host_refusal_rendered")
            ),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn tool_result_host_limit_cases_accept_a_runner_whose_host_counts_utf8_bytes() {
    // A host that counts UTF-8 bytes, so the kit's expectations go through
    // the byte unit: its limit is close to the shared byte limit, and the
    // characters outside the BMP in the cases' text count four each.
    for defects in [
        Defects::default(),
        Defects {
            host_refusal_plain: true,
            ..Defects::default()
        },
    ] {
        let mut subject = host_limited(defects);
        subject.host_limit = cortexkit_role_llm_runner::tool_result_limit::HostErrorLimit::new(
            cortexkit_role_llm_runner::tool_result_limit::HostUnit::Utf8Bytes,
            49_115,
            "\n",
        );
        let report = run(&subject).await;
        for case in TOOL_RESULT_HOST_LIMIT_CASES {
            assert_eq!(
                report.outcome(case),
                Some(&CaseOutcome::Passed),
                "{case}: {}",
                report.render()
            );
        }
    }
}

#[tokio::test]
async fn tool_result_host_limit_cases_are_skipped_without_the_capability() {
    let report = run(&cutting(Defects::default())).await;
    for case in TOOL_RESULT_HOST_LIMIT_CASES {
        assert!(
            matches!(report.outcome(case), Some(CaseOutcome::Skipped { missing })
                if missing == &vec![Capability::ToolResultHostLimit]),
            "{case}: {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn tool_result_host_limit_faulty_runners_fail_by_case_name() {
    for (defects, case, expected) in [
        (
            Defects {
                host_limit_unreported: true,
                ..Defects::default()
            },
            "tool_result_cut_host_legacy_error",
            "host_error_limit returns None",
        ),
        (
            Defects {
                host_limit_unreported: true,
                ..Defects::default()
            },
            "tool_result_cut_host_refusal_rendered",
            "host_error_limit returns None",
        ),
        (
            Defects {
                host_legacy_shared_only: true,
                ..Defects::default()
            },
            "tool_result_cut_host_legacy_error",
            "no cut result for the call",
        ),
        (
            Defects {
                host_refusal_unrendered: true,
                ..Defects::default()
            },
            "tool_result_cut_host_refusal_rendered",
            "cut_refusal_for_host_rendered gives",
        ),
    ] {
        let report = run(&host_limited(defects)).await;
        let reason = failed(&report, case);
        assert!(reason.contains(expected), "{case}: {reason}");
        assert!(
            report.render().contains(&format!("FAIL {case}")),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn tool_result_host_legacy_case_rejects_wrapper_counts() {
    let report = run(&host_limited(Defects {
        host_legacy_measures_wrapper: true,
        ..Defects::default()
    }))
    .await;
    let case = "tool_result_cut_host_legacy_error";
    let reason = failed(&report, case);
    // The wrapper escapes the output's newlines, so its counts report no
    // omitted lines instead of the lines omitted from the selected output.
    assert!(
        reason.starts_with("the runner recorded lines_omitted 0 ")
            && !reason.contains(", expected 0 and "),
        "{case}: {reason}"
    );
    assert!(report.render().contains(&format!("FAIL {case}")));
}

const PROGRAM_DATA_CASES: &[&str] = &[
    "tool_result_cut_program_data_short",
    "tool_result_cut_program_data_bytes",
    "tool_result_cut_program_data_lines",
    "tool_result_cut_program_data_error",
    "tool_result_cut_program_data_empty",
    "tool_result_cut_program_data_invalid",
];

#[tokio::test]
async fn tool_result_program_data_cases_accept_selected_model_output() {
    let report = run(&cutting(Defects::default())).await;
    for case in PROGRAM_DATA_CASES {
        assert_eq!(
            report.outcome(case),
            Some(&CaseOutcome::Passed),
            "{case}: {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn tool_result_program_data_text_only_uses_native_stored_status() {
    let report = run(&cutting(Defects {
        program_data_text_only: Some("observed"),
        program_data_invalid_text: Some(concat!(
            "outcome_unknown: this tool call was sent and may have run, but no usable result was ",
            "received: Tool returned no model-facing content. Check before trying again.\ncode: outcome_unknown"
        )),
        ..Defects::default()
    }))
    .await;
    for case in PROGRAM_DATA_CASES {
        assert_eq!(
            report.outcome(case),
            Some(&CaseOutcome::Passed),
            "{case}: {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn tool_result_program_data_text_only_requires_exactly_one_correct_stored_status() {
    for (mode, reason) in [
        ("wrong", "the native stored error status does not match"),
        ("missing", "no native stored error status"),
        ("duplicate", "multiple native stored error statuses"),
    ] {
        let report = run(&cutting(Defects {
            program_data_text_only: Some(mode),
            ..Defects::default()
        }))
        .await;
        for case in [
            "tool_result_cut_program_data_short",
            "tool_result_cut_program_data_error",
        ] {
            assert!(
                failed(&report, case).contains(reason),
                "{}",
                report.render()
            );
            assert!(report.render().contains(&format!("FAIL {case}")));
        }
    }
}

#[tokio::test]
async fn tool_result_program_data_text_only_still_checks_the_observed_wire() {
    for (mode, text, case, reason) in [
        (
            "no_opt_in",
            None,
            "tool_result_cut_program_data_error",
            "wrong tool-result error state",
        ),
        (
            "wire_error",
            None,
            "tool_result_cut_program_data_short",
            "wrong tool-result error state",
        ),
        (
            "wire_error",
            None,
            "tool_result_cut_program_data_error",
            "differs from the reply without program data",
        ),
        (
            "wire_code",
            Some("Tool returned no model-facing content. Check before trying again."),
            "tool_result_cut_program_data_invalid",
            "differs from the reply without program data",
        ),
        (
            "observed",
            Some("Tool returned no model-facing content. Check before trying again.\ncode: other"),
            "tool_result_cut_program_data_invalid",
            "expected uncut text",
        ),
    ] {
        let report = run(&cutting(Defects {
            program_data_text_only: Some(mode),
            program_data_invalid_text: text,
            ..Defects::default()
        }))
        .await;
        assert!(
            failed(&report, case).contains(reason),
            "{}",
            report.render()
        );
        assert!(report.render().contains(&format!("FAIL {case}")));
    }
}

#[tokio::test]
async fn tool_result_program_data_cases_reject_a_raw_model_request_leak() {
    let report = run(&cutting(Defects {
        program_data_leaks_raw: true,
        ..Defects::default()
    }))
    .await;
    for case in PROGRAM_DATA_CASES {
        assert!(
            failed(&report, case).ends_with("program-data marker reached the raw model request")
        );
        assert!(report.render().contains(&format!("FAIL {case}")));
    }
    assert!(!report.render().contains("program-data-marker"));
}

#[tokio::test]
async fn tool_result_program_data_invalid_accepts_only_fixed_retry_caution() {
    let case = "tool_result_cut_program_data_invalid";
    const RETRY_WITH_CODE: &str = concat!(
        "outcome_unknown: this tool call was sent and may have run, but no usable result was ",
        "received: Tool returned no model-facing content. Check before trying again.\ncode: outcome_unknown"
    );
    for text in [
        "Tool returned no model-facing content. Check before trying again.",
        "Tool returned no model-facing content.\ncode: outcome_unknown",
        RETRY_WITH_CODE,
    ] {
        let report = run(&cutting(Defects {
            program_data_invalid_text: Some(text),
            ..Defects::default()
        }))
        .await;
        assert_eq!(
            report.outcome(case),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
    }
    for (text, varies, diagnostic) in [
        ("Raw body: Tool returned no model-facing content. Check before trying again.", false, "expected uncut text"),
        ("Tool returned no model-facing content. Check before trying again.\ncode: outcome_unknown\nextra", false, "expected uncut text"),
        (RETRY_WITH_CODE, true, "differs from the reply without program data"),
    ] {
        let report = run(&cutting(Defects {
            program_data_invalid_text: Some(text),
            program_data_invalid_text_varies: varies,
            ..Defects::default()
        })).await;
        assert!(failed(&report, case).contains(diagnostic));
        assert!(report.render().contains(&format!("FAIL {case}")));
    }
}

#[tokio::test]
async fn tool_result_program_data_invalid_rejects_unmarked_envelope_as_json() {
    let report = run(&cutting(Defects {
        program_data_unmarked_as_standalone: true,
        ..Defects::default()
    }))
    .await;
    let case = "tool_result_cut_program_data_invalid";
    assert!(failed(&report, case).starts_with("no content or status fields (absent program data):"));
    assert!(report.render().contains(&format!("FAIL {case}")));
}

#[tokio::test]
async fn tool_result_program_data_respects_the_hosts_successful_text_cap() {
    use cortexkit_role_llm_runner::tool_result_limit::{HostErrorLimit, HostUnit};
    let subject = |ignored| {
        let mut subject = host_limited(Defects {
            host_success_limit_ignored: ignored,
            ..Defects::default()
        });
        subject.host_success_limit = Some(HostErrorLimit::new(HostUnit::Utf8Bytes, 10_240, "\n"));
        subject
    };
    let report = run(&subject(false)).await;
    for case in PROGRAM_DATA_CASES.iter().chain(&[
        "tool_result_cut_over_bytes",
        "tool_result_cut_note_starts_its_line",
        "tool_result_cut_over_lines",
    ]) {
        assert_eq!(
            report.outcome(case),
            Some(&CaseOutcome::Passed),
            "{case}: {}",
            report.render()
        );
    }
    let report = run(&subject(true)).await;
    for (case, reason) in [
        ("tool_result_cut_program_data_bytes", "exactly the note"),
        ("tool_result_cut_over_bytes", "recorded lines_omitted"),
    ] {
        assert!(
            failed(&report, case).contains(reason),
            "{}",
            report.render()
        );
        assert!(report.render().contains(&format!("FAIL {case}")));
    }
}

#[tokio::test]
async fn tool_result_program_data_cases_reject_incorrect_selection_or_cut() {
    for (defects, cases, diagnostic) in [
        (
            Defects {
                program_data_leaks_rendered: true,
                ..Defects::default()
            },
            PROGRAM_DATA_CASES,
            "marker reached model input",
        ),
        (
            Defects {
                cut_without_note: true,
                ..Defects::default()
            },
            &["tool_result_cut_program_data_bytes"][..],
            "doesn't end with exactly the note",
        ),
        (
            Defects {
                cut_lines_omitted_off: true,
                ..Defects::default()
            },
            &["tool_result_cut_program_data_lines"][..],
            "stored cut facts",
        ),
        (
            Defects {
                program_data_fallback_to_wrapper: true,
                ..Defects::default()
            },
            &[
                "tool_result_cut_program_data_empty",
                "tool_result_cut_program_data_invalid",
            ][..],
            "the model",
        ),
    ] {
        let report = run(&cutting(defects)).await;
        for case in cases {
            let reason = failed(&report, case);
            assert!(reason.contains(diagnostic), "{case}: {reason}");
            assert!(report.render().contains(&format!("FAIL {case}")));
        }
    }
}

#[tokio::test]
async fn tool_result_host_legacy_case_is_inapplicable_without_scripted_legacy_errors() {
    let report = run(&host_limited(Defects {
        error_result_unscriptable: true,
        ..Defects::default()
    }))
    .await;
    assert!(
        matches!(
            report.outcome("tool_result_cut_host_legacy_error"),
            Some(CaseOutcome::Inapplicable { reason }) if reason.contains("can't script")
        ),
        "{}",
        report.render()
    );
}
