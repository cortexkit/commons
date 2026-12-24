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

rejects_fault!(gemini_live_token_repeat, "changed interaction_id");

/// For each member that can differ, a provider that answers the repeat with a token
/// and one that refuses it but ends or changes the recorded call.
#[tokio::test]
async fn gemini_live_token_repeat_other_call() {
    let case = "gemini_live_token_repeat_other_call";
    for (fault, message) in [
        (
            "gemini_live_repeat_other_model_answered",
            "repeat with another model: token request was accepted instead of call_id_reuse",
        ),
        (
            "gemini_live_repeat_other_agent_answered",
            "repeat with another agent_id: token request was accepted instead of call_id_reuse",
        ),
        (
            "gemini_live_repeat_other_model_ends_call",
            "correct repeat after another model",
        ),
        (
            "gemini_live_repeat_other_agent_changes_call",
            "refused repeat changed the recorded call's model or agent",
        ),
    ] {
        let bad = run_case(&Fake::new(Some(fault), true, true).with_gemini_live(), case).await;
        assert!(
            matches!(bad, Outcome::Failed(ref reason)
                if reason.starts_with(&format!("{case}:")) && reason.contains(message)),
            "{case} with {fault}: {bad:?}"
        );
    }
}
rejects_fault!(
    gemini_live_tool_idempotency,
    "emitted another tool_call event"
);
rejects_fault!(gemini_live_tool_deadline, "first-receipt deadline");
rejects_fault!(gemini_live_report_once, "billed input tokens did not match");
rejects_fault!(gemini_live_final_reports, "wrong incomplete marker");
rejects_fault!(gemini_live_ended_unchanged, "emitted another watch event");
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
