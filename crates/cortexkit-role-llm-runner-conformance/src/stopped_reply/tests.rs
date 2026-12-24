use super::PREFIX;
use crate::{
    cases::Ending,
    step_hooks::{
        fake::{Fault, HookRunner},
        tests::{check_faults, check_passes, outcomes},
    },
};

fn stop_case(name: &str) -> bool {
    name.starts_with(PREFIX)
}

#[tokio::test]
async fn a_correct_runner_passes_both_cases() {
    check_passes(stop_case).await;
}

#[tokio::test]
async fn each_faulty_runner_fails_exactly_its_case() {
    check_faults(
        &[
            (
                Fault::KeepsStopped,
                "stopped_reply_dropped",
                "holds words of the unfinished reply",
            ),
            (
                Fault::TellsModel,
                "stopped_reply_dropped",
                "the model isn't told that a person stopped it",
            ),
            (
                Fault::DropsRanReply,
                "stopped_reply_tool_ran",
                "the tool of the stopped reply had run, but the reply's text is missing",
            ),
        ],
        stop_case,
    )
    .await;
}

/// A runner that waits for the whole reply before it starts a tool drops the
/// reply with its call.
#[tokio::test]
async fn a_reply_whose_tool_never_ran_is_dropped_with_its_call() {
    for (fault, says) in [
        (None, "starts no tool while the reply is still arriving"),
        (
            Some((Fault::KeepsStopped, "stopped_reply_tool_ran")),
            "whose tool never ran was kept",
        ),
    ] {
        let mut fake = HookRunner::new(fault);
        fake.streams_tools = false;
        let outcome = outcomes(&fake, |name| name == "stopped_reply_tool_ran").await;
        let said = match &outcome[0].1 {
            Ok(Ending::PassedWithInapplicableRule(reason)) => reason,
            Err(reason) => reason,
            Ok(_) => panic!("the case passed as if a tool had run"),
        };
        assert!(said.contains(says), "{said}");
        assert_eq!(outcome[0].1.is_err(), fault.is_some());
    }
}

#[tokio::test]
async fn without_a_hold_in_the_middle_of_an_answer_the_cases_are_inapplicable() {
    let mut fake = HookRunner::new(None);
    fake.fixtures = false;
    for (name, outcome) in outcomes(&fake, stop_case).await {
        assert!(matches!(outcome, Ok(Ending::Inapplicable(_))), "{name}");
    }
}
