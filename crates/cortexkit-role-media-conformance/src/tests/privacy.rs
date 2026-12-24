use super::*;

const JOB: &str = "privacy_remote_job_refused";
const ACCEPTED_JOB: &str = "privacy_accepted_job_repeat_and_queue";
const STREAM: &str = "privacy_remote_stream_refused";
const TOKEN: &str = "privacy_remote_token_refused";

#[tokio::test]
async fn privacy_cases_reject_faulty_providers_by_case_name() {
    for (case, fault, message) in [
        (
            JOB,
            "privacy_ignored",
            "accepted instead of privacy_local_only",
        ),
        (JOB, "privacy_refuses_after_admission", "reached routing"),
        (ACCEPTED_JOB, "privacy_queued_job_runs", "expected failed"),
        (
            ACCEPTED_JOB,
            "privacy_queued_job_other_code",
            "did not fail with permanent privacy_local_only",
        ),
        (STREAM, "privacy_ignored", "opened with a remote engine"),
        (STREAM, "privacy_refuses_after_admission", "reached routing"),
        (
            TOKEN,
            "privacy_ignored",
            "accepted instead of privacy_local_only",
        ),
        (TOKEN, "privacy_refuses_after_admission", "reached routing"),
        (
            TOKEN,
            "privacy_before_unknown_agent",
            "expected unknown_agent",
        ),
        (
            TOKEN,
            "privacy_token_as_stream",
            "accepted instead of privacy_local_only",
        ),
        (
            TOKEN,
            "privacy_live_repeat_unchecked",
            "accepted instead of privacy_local_only",
        ),
    ] {
        let bad = run_case(&Fake::new(Some(fault), true, true).with_openai_live(), case).await;
        assert!(
            matches!(bad, Outcome::Failed(ref reason)
                if reason.starts_with(&format!("{case}:")) && reason.contains(message)),
            "{case} with {fault}: {bad:?}"
        );
    }
}

#[tokio::test]
async fn privacy_cases_need_the_rule_hook() {
    for case in [JOB, ACCEPTED_JOB, STREAM, TOKEN] {
        let outcome = run_case(&Fake::new(None, true, true).without_media_rule(), case).await;
        assert!(
            matches!(outcome, Outcome::NotApplicable(ref reason) if reason.contains("configure_media_rule")),
            "{case}: {outcome:?}"
        );
    }
}

#[tokio::test]
async fn privacy_token_case_checks_gemini_live_alone() {
    let gemini = |fault| Fake::new(fault, true, true).with_gemini_live();
    assert_eq!(run_case(&gemini(None), TOKEN).await, Outcome::Passed);
    for fault in ["privacy_ignored", "privacy_token_as_stream"] {
        let bad = run_case(&gemini(Some(fault)), TOKEN).await;
        assert!(
            matches!(bad, Outcome::Failed(ref reason)
                if reason.starts_with(&format!("{TOKEN}:"))
                    && reason.contains("accepted instead of privacy_local_only")),
            "{fault}: {bad:?}"
        );
    }
}
