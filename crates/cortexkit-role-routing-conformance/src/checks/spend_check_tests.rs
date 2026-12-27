use super::{
    select_engine::fake::{Defects, FakeSubject},
    *,
};
use crate::report::CheckOutcome;

#[tokio::test]
async fn spend_check_cases_accept_a_conforming_router() {
    let subject = FakeSubject::new(Defects::default());
    for (name, _) in FAULTS {
        assert_eq!(
            Suite::new(&subject).run(name).await,
            Ok(Ending::Passed),
            "{name}"
        );
    }
}

const FAULTS: &[(&str, &str)] = &[
    ("spend_check_only_opted_in", "spend_check_refuses_legacy"),
    ("spend_check_only_opted_in", "spend_check_takes_one_word"),
    (
        "spend_check_admission_not_recorded",
        "spend_check_records_admission",
    ),
    (
        "spend_check_admission_not_recorded",
        "spend_check_places_admission",
    ),
    (
        "spend_check_admission_not_recorded",
        "spend_check_adds_detail",
    ),
    (
        "spend_check_continuation_not_recorded",
        "spend_check_records_continuation",
    ),
    ("spending_unsettled_opt_in", "unsettled_only_one_word"),
    ("spending_unsettled_opt_in", "unsettled_asks_on_legacy"),
    (
        "spending_unsettled_opt_in",
        "unsettled_accepts_choice_without_words",
    ),
    ("spending_unsettled_admission", "unsettled_changes_delay"),
    (
        "spending_unsettled_admission",
        "unsettled_passes_over_account",
    ),
    (
        "spending_unsettled_admission",
        "unsettled_records_admission",
    ),
    (
        "spending_unsettled_continuation",
        "unsettled_records_continuation",
    ),
    (
        "spending_unsettled_changed_choice",
        "unsettled_grants_changed_choice",
    ),
    (
        "spending_unsettled_changed_choice",
        "unsettled_asks_about_changed_choice",
    ),
    (
        "spending_unsettled_unanswered_choice",
        "unsettled_grants_without_answer",
    ),
];

#[tokio::test]
async fn spend_check_faults_are_reported_by_check_name() {
    for &(name, fault) in FAULTS {
        let subject = FakeSubject::new(Defects {
            extension: Some(fault),
            ..Defects::default()
        });
        let spec = crate::CHECKS.iter().find(|spec| spec.name == name).unwrap();
        let result = crate::runner::run_check(&Suite::new(&subject), spec).await;
        assert_eq!(result.check, name);
        assert!(
            matches!(result.outcome, CheckOutcome::Failed { .. }),
            "{fault}: {result:?}"
        );
    }
}
