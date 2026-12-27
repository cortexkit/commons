use super::*;

const FAULTS: &[(&str, &str, &str)] = &[
    ("follows_folder_new_place", "uses_original", "worked in"),
    (
        "follows_folder_missing_direct",
        "drops_path",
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
        subject
            .capabilities
            .extend([Capability::FollowsFolder, Capability::SendStatus]);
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
async fn follows_folder_faults_fail_each_case_by_name() {
    for &(name, fault, expected) in FAULTS {
        let report = exercise(&subject(true, true, Some((name, fault)))).await;
        let reason = failed(&report, name);
        assert!(reason.contains(expected), "{name}: {reason}");
        assert_none_failed_but(&report, &[name]);
    }
}
