use super::*;

const CASE: &str = "attachments_retains_undelivered_upload";

async fn exercise(defect: Option<&'static str>) -> SuiteReport {
    let mut subject = FakeSubject::new(Defects {
        undelivered_upload: defect,
        ..Defects::default()
    });
    subject.capabilities.extend([
        Capability::Attachments,
        Capability::DeliveryOrder,
        Capability::SendStatus,
    ]);
    let dir = tempfile::tempdir().unwrap();
    run_suite_with(
        &subject,
        dir.path(),
        SuiteOptions::new().only(|name| {
            matches!(
                name,
                CASE | "attachments_lifecycle" | "send_not_delivered_routing_refused_final"
            )
        }),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn attachments_retains_undelivered_upload_passes() {
    let report = exercise(None).await;
    for name in [
        CASE,
        "attachments_lifecycle",
        "send_not_delivered_routing_refused_final",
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
async fn attachments_retains_undelivered_upload_catches_each_bad_expiry_or_lookup() {
    for (fault, expected) in [
        (
            "forgets_undelivered_id",
            "named upload: upload_status expected committed",
        ),
        (
            "keeps_unnamed_twin",
            "unnamed upload: upload_status expected gone/0",
        ),
        (
            "leaks_id_across_sessions",
            "another session's upload: upload_status expected gone/0",
        ),
    ] {
        let report = exercise(Some(fault)).await;
        let reason = failed(&report, CASE);
        assert!(reason.contains(expected), "{fault}: {reason}");
        assert_none_failed_but(&report, &[CASE]);
    }
}

#[tokio::test]
async fn attachments_retains_undelivered_upload_names_missing_expiry_fixture() {
    let report = exercise(Some("no_expiry_fixture")).await;
    assert!(
        matches!(report.outcome(CASE), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("expire_unused_uploads")),
        "{}",
        report.render()
    );
    assert_none_failed_but(&report, &[]);
}
