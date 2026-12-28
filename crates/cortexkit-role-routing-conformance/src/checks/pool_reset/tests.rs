use super::{
    super::select_engine::fake::{Defects, FakeSubject},
    *,
};
use crate::{report::CheckOutcome, runner::run_check, CHECKS};

const FAULTS: &[(&str, &str, &str)] = &[
    (
        "pool_reset_distinct_accounts",
        "pool_reset_counts_sign_ins",
        "does not match",
    ),
    (
        "pool_reset_working_sign_ins",
        "pool_reset_counts_broken_sign_in",
        "does not match",
    ),
    (
        "pool_reset_earliest_account",
        "pool_reset_uses_failed_account",
        "does not match",
    ),
    (
        "pool_reset_last_window",
        "pool_reset_takes_first_window",
        "does not match",
    ),
    (
        "pool_reset_provider_time_only",
        "pool_reset_uses_retry_after",
        "does not match",
    ),
    (
        "pool_reset_provider_time_only",
        "pool_reset_uses_unsourced_time",
        "does not match",
    ),
    (
        "pool_reset_time_needs_window",
        "pool_reset_time_without_window",
        "malformed pool_reset",
    ),
    (
        "pool_reset_unknown_count",
        "pool_reset_guesses_one",
        "unexpected pool_reset",
    ),
    (
        "pool_reset_quota_only",
        "pool_reset_on_concurrency",
        "unexpected pool_reset",
    ),
    (
        "pool_reset_refusal_keeps_recheck",
        "pool_reset_changes_reset_at_ms",
        "reset_at_ms changed",
    ),
    (
        "pool_reset_hold_keeps_recheck",
        "pool_reset_changes_until_ms",
        "until_ms changed",
    ),
];

#[tokio::test]
async fn pool_reset_accepts_conforming_router() {
    let subject = FakeSubject::new(Defects::default());
    for spec in CHECKS
        .iter()
        .filter(|spec| spec.name.starts_with("pool_reset_"))
    {
        assert_eq!(
            run_check(&Suite::new(&subject), spec).await.outcome,
            CheckOutcome::Passed,
            "{}",
            spec.name
        );
    }
}

#[tokio::test]
async fn pool_reset_reports_each_fault_by_check_name() {
    for &(name, fault, message) in FAULTS {
        let subject = FakeSubject::new(Defects {
            extension: Some(fault),
            ..Defects::default()
        });
        let spec = CHECKS.iter().find(|spec| spec.name == name).unwrap();
        let result = run_check(&Suite::new(&subject), spec).await;
        assert_eq!(result.check, name);
        assert!(
            matches!(&result.outcome, CheckOutcome::Failed { reason } if reason.contains(message)),
            "{fault}: {result:?}"
        );
    }
}
