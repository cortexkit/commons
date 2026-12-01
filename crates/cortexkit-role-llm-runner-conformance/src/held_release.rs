//! Releasing a held call on the person's steer (`held_release`, CONTRACT
//! §9.26), with a real scripted provider and independent observations.

use crate::{
    cases::{Case, Ending},
    drive::{call, decode, expect_ok, head, result_marker, wait_run_end, MAX_POLLS},
    route::RunnerRoute,
    subject::{LlmRunnerSubject, ScriptedPart, ScriptedTurn},
};
use cortexkit_role_llm_runner::{capabilities, ops, run::RunStatus, send::SendReply};
use serde_json::{json, Map, Value};

pub(crate) const STEER_JOINS: &str = "held_release_steer_joins_first_step_boundary";
pub(crate) const RESULT_NO_NOTICE: &str = "held_release_accepted_result_no_notice";

/// What the provider fixture and the host store saw, read from outside the
/// runner: the call's key as the provider received it, every `tool.yield`
/// request the provider received for the call, and every notice stored in
/// the session (each with its `sender`, `notice` mark and `text`).
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct HeldReleaseObservation {
    pub call_key: String,
    pub yield_requests: Vec<Value>,
    pub notices: Vec<Value>,
}

/// `continuation` is the rendered input of the first model request after the
/// hold, if there was one.
fn check(
    name: &str,
    observation: &HeldReleaseObservation,
    continuation: Option<&str>,
    steer: &str,
    marker: &str,
    provider: &str,
) -> Result<(), String> {
    if observation.call_key.is_empty()
        || observation.yield_requests.len() != 1
        || observation.yield_requests[0]["arguments"]["call_key"] != observation.call_key
        || observation.yield_requests[0]["arguments"]["reason"] != "person_message"
    {
        return Err("expected exactly one person_message release for the held call".into());
    }
    let rendered = continuation.ok_or("no model request followed the held call")?;
    match name {
        STEER_JOINS if !rendered.contains(steer) => {
            Err("the steer did not join the continued run at its first step boundary".into())
        }
        RESULT_NO_NOTICE if !rendered.contains(marker) => {
            Err("the release result was not used as the call's tool result".into())
        }
        RESULT_NO_NOTICE
            if observation.notices.iter().any(|notice| {
                notice["sender"] == provider
                    || notice["text"]
                        .as_str()
                        .is_some_and(|text| text.contains(&observation.call_key))
            }) =>
        {
            Err("the runner delivered a late-result notice for a released call".into())
        }
        _ => Ok(()),
    }
}

pub(crate) async fn run<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let describe = case.checked_describe().await?;
    if !describe.declares(capabilities::HELD_RELEASE) {
        return Ok(Ending::Inapplicable(
            "runner does not declare held_release".into(),
        ));
    }
    if case.subject.plan_sender().is_none() {
        return Ok(Ending::Inapplicable(
            "adapter supplies no named sender fixture".into(),
        ));
    }
    let tool = case.mint.call(name);
    let turns = vec![
        ScriptedTurn::new(vec![ScriptedPart::ToolCall(tool.clone())]),
        ScriptedTurn::new(vec![case.mint.text("after-release").0]),
    ];
    let (session, sender) =
        crate::delivery_order::sender_session_with_person(case, name, turns, true, true, true)
            .await?;
    if !case
        .subject
        .install_held_release(&session.name, &tool.arguments)
        .await
        .map_err(|e| e.to_string())?
    {
        return Ok(Ending::Inapplicable(
            "adapter supplies no held-release provider".into(),
        ));
    }
    let start: SendReply = decode(
        "start held call",
        expect_ok(
            "start held call",
            call(
                &session.route,
                ops::SESSION_SEND,
                crate::send_helpers::params(
                    case,
                    &session,
                    None,
                    "start work",
                    &case.mint.next("start"),
                    &Map::new(),
                ),
            )
            .await?,
        )?,
    )?;
    case.subject
        .await_held_reply(&tool.arguments)
        .await
        .map_err(|e| format!("observing the provider's held reply: {e}"))?;
    let run_id = head(&session.route)
        .await?
        .last_run_state
        .ok_or("no active run")?
        .run_id;
    // The steer must reach a run that already waits on the hold. Where the
    // runner serves run.status, wait for the held wait it reports.
    if describe.declares(capabilities::RUN_STATUS) {
        let mut waiting = false;
        for _ in 0..MAX_POLLS {
            let status: RunStatus = decode(
                "run.status",
                expect_ok(
                    "run.status",
                    call(&session.route, ops::RUN_STATUS, json!({"run_id":run_id})).await?,
                )?,
            )?;
            if status.is_held_wait() {
                waiting = true;
                break;
            }
            case.subject.pause().await;
        }
        if !waiting {
            return Err(format!("{name}: the run never waited on the held call"));
        }
    } else {
        case.subject.pause().await;
    }
    let before = case
        .subject
        .model_requests(&session.name)
        .await
        .map_err(|e| e.to_string())?
        .len();
    let steer = case.mint.next("person-steer");
    let mut fields = Map::new();
    fields.insert("delivery".into(), json!("steer"));
    expect_ok(
        "person steer",
        call(
            &sender,
            ops::SESSION_SEND,
            crate::send_helpers::params(
                case,
                &session,
                None,
                &steer,
                &case.mint.next("person-send"),
                &fields,
            ),
        )
        .await?,
    )?;
    wait_run_end(case.subject, &session.route, case.declared, None, &start).await?;
    let observation = case
        .subject
        .observe_held_release(&session.name, &tool.arguments)
        .await
        .map_err(|e| e.to_string())?;
    let requests = case
        .subject
        .model_requests(&session.name)
        .await
        .map_err(|e| e.to_string())?;
    let continuation = requests
        .get(before)
        .map(|request| request.rendered.join("\n"));
    check(
        name,
        &observation,
        continuation.as_deref(),
        &steer,
        &result_marker(&tool),
        &case.subject.tool_provider_module(),
    )
    .map_err(|e| format!("{name}: {e}"))?;
    Ok(Ending::Passed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One deliberate runner violation per case.
    #[derive(Clone, Copy, PartialEq)]
    enum Fault {
        None,
        /// The steer waits for the run's end instead of its next step.
        DeferSteer,
        /// The release result is not used as the call's tool result.
        DropResult,
        /// The released call gets a late-result notice, as a yielded call would.
        Notice,
        /// No release is sent at all.
        NoRelease,
    }

    fn execute(fault: Fault) -> (HeldReleaseObservation, String) {
        let mut observation = HeldReleaseObservation {
            call_key: "call-1".into(),
            ..Default::default()
        };
        if fault != Fault::NoRelease {
            observation.yield_requests.push(
                json!({"name":"tool.yield","arguments":{"call_key":"call-1","reason":"person_message"}}),
            );
        }
        if fault == Fault::Notice {
            observation
                .notices
                .push(json!({"sender":"provider","notice":true,"text":"call-1 finished"}));
        }
        let mut rendered = vec!["start work"];
        if fault != Fault::DropResult {
            rendered.push("release-result");
        }
        if fault != Fault::DeferSteer {
            rendered.push("person steer");
        }
        (observation, rendered.join("\n"))
    }

    fn verdict(name: &str, fault: Fault) -> Result<(), String> {
        let (observation, rendered) = execute(fault);
        check(
            name,
            &observation,
            Some(&rendered),
            "person steer",
            "release-result",
            "provider",
        )
        .map_err(|error| format!("{name}: {error}"))
    }

    #[test]
    fn held_release_cases_are_listed() {
        for name in [STEER_JOINS, RESULT_NO_NOTICE] {
            assert!(
                crate::CASES.iter().any(|spec| spec.name == name),
                "missing {name}"
            );
        }
    }

    #[test]
    fn held_release_faulty_runners_fail_each_named_case() {
        for (name, fault, why) in [
            (
                STEER_JOINS,
                Fault::DeferSteer,
                "did not join the continued run",
            ),
            (
                STEER_JOINS,
                Fault::NoRelease,
                "exactly one person_message release",
            ),
            (
                RESULT_NO_NOTICE,
                Fault::DropResult,
                "not used as the call's tool result",
            ),
            (
                RESULT_NO_NOTICE,
                Fault::Notice,
                "late-result notice for a released call",
            ),
        ] {
            verdict(name, Fault::None).unwrap();
            let error = verdict(name, fault).unwrap_err();
            assert!(error.starts_with(name), "{error}");
            assert!(error.contains(why), "{error}");
        }
    }

    #[test]
    fn held_release_without_a_continuation_fails() {
        let (observation, _) = execute(Fault::None);
        let error = check(STEER_JOINS, &observation, None, "s", "m", "p").unwrap_err();
        assert!(error.contains("no model request followed"), "{error}");
    }

    async fn operational_case(name: &str, fixture: bool) -> Result<Ending, String> {
        use crate::{
            drive::Mint,
            fork_fake::{CallYieldFixture, Defects, FakeSubject},
            subject::Capability,
        };
        use cortexkit_role_harness::CrashDriver;

        let mut fake = FakeSubject::new(Defects::default());
        fake.call_yield_fixture = Some(CallYieldFixture::OnePollLate);
        fake.held_release_fixture = fixture;
        fake.held_calls_group = true;
        fake.advertise_status = true;
        fake.capabilities.extend([
            Capability::Plans,
            Capability::DeliveryOrder,
            Capability::Notices,
            Capability::MessageMarks,
            Capability::RunStatus,
            Capability::ReadDisplayFacts,
            Capability::HistoryDisplay,
            Capability::LiveEvents,
        ]);
        let declared = fake.capabilities();
        let mint = Mint::default();
        let root = tempfile::tempdir().unwrap();
        let mut driver = CrashDriver::new(&fake);
        let handle = driver.spawn(root.path()).await.unwrap();
        let case = Case {
            subject: &fake,
            handle: &handle,
            declared: &declared,
            mint: &mint,
        };
        case.run(name).await
    }

    #[tokio::test]
    async fn held_release_cases_pass_against_the_faithful_fake() {
        for name in [STEER_JOINS, RESULT_NO_NOTICE] {
            let describe = |ending: Result<Ending, String>| match ending {
                Ok(Ending::Passed) => "passed".to_owned(),
                Ok(Ending::Inapplicable(reason)) => format!("inapplicable: {reason}"),
                Ok(_) => "another ending".to_owned(),
                Err(error) => format!("failed: {error}"),
            };
            let ending = describe(operational_case(name, true).await);
            assert_eq!(ending, "passed", "{name}");
            let ending = describe(operational_case(name, false).await);
            assert_eq!(
                ending, "inapplicable: runner does not declare held_release",
                "{name}"
            );
        }
    }
}
