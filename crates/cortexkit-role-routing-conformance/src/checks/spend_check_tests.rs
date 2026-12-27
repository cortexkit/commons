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
