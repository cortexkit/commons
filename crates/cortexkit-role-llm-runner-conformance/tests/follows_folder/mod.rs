use super::*;

const FAULTS: &[(&str, &str, &str)] = &[
    ("follows_folder_new_place", "uses_original", "worked in"),
    (
        "follows_folder_missing_direct",
        "drops_path",
        "wrong workdir_missing detail",
    ),
    (
        "follows_folder_missing_direct",
        "another_folder_in_causes",
        "wrong workdir_missing detail",
    ),
    (
        "follows_folder_missing_queued",
        "skips_queued_check",
        "queued workdir refusal",
    ),
    (
        "follows_folder_file_in_its_place",
        "accepts_file",
        "not refused",
    ),
    (
        "follows_folder_owner_silent",
        "forgets_latest_epoch",
        "worked in",
    ),
];

const RULE_FAULTS: &[(&str, &str, &[&str])] = &[
    (
        "ignores_head_kind",
        "",
        &[
            "follows_folder_head_waits",
            "follows_folder_head_queued_waits",
        ],
    ),
    (
        "guesses_unknown_folderless",
        "",
        &[
            "follows_folder_unknown_waits",
            "follows_folder_unknown_queued_waits",
        ],
    ),
    (
        "uses_previous_when_empty",
        "",
        &[
            "follows_folder_previously_local_waits",
            "follows_folder_previously_local_queued_waits",
        ],
    ),
    (
        "blocks_known_folderless",
        "transient",
        &["follows_folder_known_folderless_runs"],
    ),
    (
        "never_retries_waiting_send",
        "did not complete after the owner named a folder",
        &[
            "follows_folder_head_queued_waits",
            "follows_folder_unknown_queued_waits",
            "follows_folder_previously_local_queued_waits",
        ],
    ),
    (
        "drops_head_epoch",
        "worked in",
        &[
            "follows_folder_head_barrier_silent",
            "follows_folder_head_barrier_restart",
        ],
    ),
    (
        "head_epoch_not_durable",
        "worked in",
        &["follows_folder_head_barrier_restart"],
    ),
    (
        "old_stamp_wins",
        "worked in",
        &[
            "follows_folder_head_barrier_silent",
            "follows_folder_head_barrier_restart",
            "follows_folder_head_barrier_old_stamp",
        ],
    ),
    (
        "head_hides_checked_start",
        "reported idle",
        &[
            "follows_folder_head_barrier_direct_start",
            "follows_folder_head_barrier_queued_start",
        ],
    ),
    (
        "uses_foreign",
        "",
        &[
            "follows_folder_foreign_waits",
            "follows_folder_foreign_queued_waits",
        ],
    ),
];

fn subject(
    declared: bool,
    fixture: bool,
    fault: Option<(&'static str, &'static str)>,
) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        follows_folder_fixture: fixture,
        follows_folder: fault,
        ..Defects::default()
    });
    if declared {
        subject.capabilities.extend([
            Capability::FollowsFolder,
            Capability::SendStatus,
            Capability::DeliveryOrder,
        ]);
    }
    subject
}

async fn exercise(subject: &FakeSubject) -> SuiteReport {
    let current = subject.current_case.clone();
    let options = SuiteOptions::new()
        .only(|name| name.starts_with("follows_folder_"))
        .with_progress(move |progress| match progress {
            SuiteProgress::CaseStarted { case, .. } => *current.lock().unwrap() = Some(*case),
            SuiteProgress::CaseFinished { .. } => *current.lock().unwrap() = None,
            _ => {}
        });
    let dir = tempfile::tempdir().unwrap();
    run_suite_with(subject, dir.path(), options).await.unwrap()
}

#[tokio::test]
async fn follows_folder_passes_with_fixture_and_skips_without_it() {
    for (declared, fixture) in [(true, true), (true, false), (false, true)] {
        let report = exercise(&subject(declared, fixture, None)).await;
        let names = CASES
            .iter()
            .map(|spec| spec.name)
            .filter(|name| name.starts_with("follows_folder_"));
        for name in names {
            if declared && fixture {
                assert_eq!(
                    report.outcome(name),
                    Some(&CaseOutcome::Passed),
                    "{}",
                    report.render()
                );
            } else if declared {
                assert!(
                    matches!(report.outcome(name), Some(CaseOutcome::SkippedWithReason { missing, reason }) if missing.is_empty() && reason.contains("adapter cannot")),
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
async fn follows_folder_waiting_direct_does_not_require_ordered_delivery() {
    let mut subject = subject(true, true, None);
    subject.capabilities.remove(&Capability::DeliveryOrder);
    let report = exercise(&subject).await;
    for (direct, queued) in [
        (
            "follows_folder_head_waits",
            "follows_folder_head_queued_waits",
        ),
        (
            "follows_folder_unknown_waits",
            "follows_folder_unknown_queued_waits",
        ),
        (
            "follows_folder_previously_local_waits",
            "follows_folder_previously_local_queued_waits",
        ),
        (
            "follows_folder_foreign_waits",
            "follows_folder_foreign_queued_waits",
        ),
    ] {
        assert_eq!(
            report.outcome(direct),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
        assert!(
            matches!(report.outcome(queued), Some(CaseOutcome::Skipped { missing }) if missing == &[Capability::DeliveryOrder]),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn follows_folder_rule_faults_fail_exactly_their_guards() {
    for &(defect, expected, guards) in RULE_FAULTS {
        let mut subject = subject(true, true, None);
        subject.defects.follows_folder_rule = Some(defect);
        let report = exercise(&subject).await;
        for case in &report.cases {
            if guards.contains(&case.case) {
                let expected = if expected.is_empty() {
                    if case.case.ends_with("queued_waits") {
                        "did not stay pending"
                    } else {
                        "not refused"
                    }
                } else {
                    expected
                };
                let reason = failed(&report, case.case);
                assert!(
                    reason.contains(expected),
                    "{defect}: {}: {reason}",
                    case.case
                );
            } else {
                assert_eq!(
                    case.outcome,
                    CaseOutcome::Passed,
                    "{defect}: {}",
                    report.render()
                );
            }
        }
        for guard in guards {
            assert!(
                report.outcome(guard).is_some(),
                "missing guard {guard} for {defect}"
            );
        }
    }
}

#[tokio::test]
async fn follows_folder_faults_fail_each_case_by_name() {
    for &(name, fault, expected) in FAULTS {
        let report = exercise(&subject(true, true, Some((name, fault)))).await;
        let reason = failed(&report, name);
        assert!(reason.contains(expected), "{name}: {reason}");
        assert_none_failed_but(&report, &[name]);
    }
}

#[tokio::test]
async fn follows_folder_refusals_may_carry_causes() {
    for name in [
        "follows_folder_missing_direct",
        "follows_folder_missing_queued",
        "follows_folder_file_in_its_place",
    ] {
        let report = exercise(&subject(true, true, Some((name, "names_it_in_causes")))).await;
        assert_none_failed_but(&report, &[]);
    }
}
