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
