use super::*;

macro_rules! rejects_fault {
    ($name:ident, $message:literal) => {
        #[tokio::test]
        async fn $name() {
            let case = stringify!($name);
            let bad = run_case(&Fake::new(Some(case), true, true).with_openai_live(), case).await;
            eprintln!("faulty {case}: {bad:?}");
            assert!(matches!(bad, Outcome::Failed(ref reason)
                if reason.starts_with(&format!("{case}:")) && reason.contains($message)));
        }
    };
}

rejects_fault!(
    openai_live_offer_before_admission,
    "offer refusal admitted, wrote usage or created a vendor session"
);
rejects_fault!(
    openai_live_offer_repeat,
    "equal offer repeat changed the recorded answer"
);
rejects_fault!(
    openai_live_offer_change_ends_call,
    "a different offer did not end the vendor session"
);
rejects_fault!(openai_live_no_call_started, "expected token_call_mismatch");
rejects_fault!(
    openai_live_video_other_protocol,
    "realtime.call_ended accepted instead of invalid_params"
);
rejects_fault!(
    openai_live_video_recorded,
    "camera time is not the smaller of video_ms and the attached duration"
);
rejects_fault!(
    openai_live_video_missing_incomplete,
    "call ended without video_ms is not incomplete"
);
rejects_fault!(
    openai_live_relay_unknown_call,
    "realtime.call_report accepted instead of unknown_call"
);
rejects_fault!(openai_live_no_say, "openai_live watch pushed say");

#[tokio::test]
async fn openai_live_cases_require_opt_in() {
    for &case in CASES.iter().filter(|case| case.starts_with("openai_live_")) {
        assert!(
            matches!(run_case(&Fake::new(None, true, true), case).await,
            Outcome::NotApplicable(ref reason) if reason.contains("openai_live_model")),
            "{case}"
        );
    }
}
