use super::*;

macro_rules! rejects_fault {
    ($name:ident, $message:literal) => {
        #[tokio::test]
        async fn $name() {
            let case = stringify!($name);
            let bad = run_case(&Fake::new(Some(case), true, true).with_gemini_live(), case).await;
            eprintln!("faulty {case}: {bad:?}");
            assert!(matches!(bad, Outcome::Failed(ref reason)
                if reason.starts_with(&format!("{case}:")) && reason.contains($message)));
        }
    };
}

rejects_fault!(
    gemini_live_protocol_before_admission,
    "changed routing or usage"
);
rejects_fault!(gemini_live_token_repeat, "changed interaction_id");
rejects_fault!(
    gemini_live_tool_idempotency,
    "emitted another tool_call event"
);
rejects_fault!(gemini_live_tool_deadline, "first-receipt deadline");
rejects_fault!(gemini_live_report_once, "billed input tokens did not match");
rejects_fault!(gemini_live_final_reports, "wrong incomplete marker");
rejects_fault!(gemini_live_ended_unchanged, "emitted another watch event");
rejects_fault!(
    gemini_live_no_say_on_dictation,
    "dictation watch pushed say"
);

const DICTATION_CASE: &str = "gemini_live_no_say_on_dictation";

fn token_refusal(code: &str, class: &str, field: &str) -> SubjectError {
    SubjectError::refused(json!({
        "code": code, "message": "fixture refusal", "detail": {"class": class, "field": field}
    }))
}

#[tokio::test]
async fn gemini_live_dictation_without_say_passes() {
    let subject = Fake::new(None, true, true).with_gemini_live();
    assert_eq!(run_case(&subject, DICTATION_CASE).await, Outcome::Passed);
}

#[tokio::test]
async fn gemini_live_dictation_unsupported_model_passes() {
    let subject = Fake::new(None, true, true)
        .with_gemini_live()
        .with_gemini_dictation_error(token_refusal("unsupported", "permanent", "model"));
    assert_eq!(run_case(&subject, DICTATION_CASE).await, Outcome::Passed);
}

#[tokio::test]
async fn gemini_live_dictation_other_token_errors_fail() {
    for (label, error) in [
        (
            "wrong code",
            token_refusal("invalid_params", "permanent", "model"),
        ),
        (
            "wrong class",
            token_refusal("unsupported", "transient", "model"),
        ),
        (
            "wrong field",
            token_refusal("unsupported", "permanent", "purpose"),
        ),
        ("adapter error", SubjectError::new("connection failed")),
    ] {
        let subject = Fake::new(None, true, true)
            .with_gemini_live()
            .with_gemini_dictation_error(error);
        let outcome = run_case(&subject, DICTATION_CASE).await;
        assert!(
            matches!(&outcome, Outcome::Failed(reason) if reason.contains("dictation token request failed")),
            "{label}: {outcome:?}"
        );
    }
}

#[tokio::test]
async fn gemini_live_cases_require_opt_in() {
    for &case in CASES.iter().filter(|case| case.starts_with("gemini_live_")) {
        assert!(
            matches!(run_case(&Fake::new(None, true, true), case).await,
            Outcome::NotApplicable(ref reason) if reason.contains("gemini_live_model")),
            "{case}"
        );
    }
}
