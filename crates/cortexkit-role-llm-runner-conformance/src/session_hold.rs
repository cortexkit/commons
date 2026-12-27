use std::{collections::BTreeSet, path::Path};

use cortexkit_role_llm_runner::{
    awaits::{reasons, RunAwaits},
    ops,
    run::{RunReason, RunState},
    send::{states, SendReply, REASON_START_REFUSED},
    session_hold::{SessionHoldReply, SessionHoldRequest, SessionHoldState},
};

use crate::{
    cases::{Case, Ending},
    drive::{
        call, decode, expect_code, expect_error, expect_ok, holding, read_all, run_result,
        send_params, send_status, wait_run_end, wait_send_run, Mint, MAX_POLLS,
    },
    route::RunnerRoute,
    subject::{Capability, LlmRunnerSubject, Script, ScriptedTurn, NO_MODEL_HOLD},
};

async fn hold<R: RunnerRoute>(
    route: &R,
    request: SessionHoldRequest,
) -> Result<SessionHoldReply, String> {
    let reply = call(
        route,
        ops::SESSION_HOLD,
        serde_json::to_value(request).expect("hold request serializes"),
    )
    .await?;
    decode(ops::SESSION_HOLD, expect_ok(ops::SESSION_HOLD, reply)?)
}

fn script(mint: &Mint) -> Script {
    Script {
        turns: (0..3)
            .map(|_| ScriptedTurn::new(vec![mint.text("reply").0]))
            .collect(),
    }
}

async fn send<S: LlmRunnerSubject>(
    subject: &S,
    route: &S::Route,
    session: &str,
    first: bool,
    id: &str,
    mode: Option<&str>,
) -> Result<SendReply, String>
where
    S::Route: RunnerRoute,
{
    let params = send_params(subject, session, first, id, id, mode);
    decode(
        ops::SESSION_SEND,
        expect_ok(
            ops::SESSION_SEND,
            call(route, ops::SESSION_SEND, params).await?,
        )?,
    )
}

async fn models<S: LlmRunnerSubject>(subject: &S, session: &str) -> Result<usize, String> {
    subject
        .model_invocations(session)
        .await
        .map_err(|error| error.to_string())
}

fn require_sleep(reply: &SendReply, reason: RunReason) -> Result<(), String> {
    if reply.state == states::PENDING
        && reply.delivered.is_none()
        && reply.send_awaits.as_ref().is_some_and(|wait| {
            let mut expected = RunAwaits::session_hold(wait.since_ms, Some(reason));
            // Causes explain the wait without changing its state.
            expected.causes.clone_from(&wait.causes);
            *wait == expected
        })
    {
        Ok(())
    } else {
        Err(format!(
            "held send must still be pending for the person, got {reply:?}"
        ))
    }
}

async fn wait_started<S: LlmRunnerSubject>(
    subject: &S,
    route: &S::Route,
    id: &str,
) -> Result<SendReply, String>
where
    S::Route: RunnerRoute,
{
    for _ in 0..MAX_POLLS {
        let reply = send_status(route, id).await?;
        if reply.state != states::PENDING && reply.send_awaits.is_none() {
            return Ok(reply);
        }
        subject.pause().await;
    }
    Err(format!("send {id} never left the hold"))
}

pub async fn run<S: LlmRunnerSubject>(case: &Case<'_, S>, name: &str) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let mut session = case
        .open(&name.replace('_', "-"), script(case.mint))
        .await?;
    let subject = case.subject;
    let route = &session.route;
    if matches!(name, "session_hold_revision" | "session_hold_stranger") {
        case.run_prompt(&mut session, "open the session").await?;
        let route = &session.route;
        let wanted = SessionHoldState::new(true, 5).with_reason(reasons::AGENT_ASLEEP);
        let installed = hold(
            route,
            SessionHoldRequest::new(true, 5).with_reason(reasons::AGENT_ASLEEP),
        )
        .await?;
        if installed.state != wanted {
            return Err(format!("owner's hold was not stored: {installed:?}"));
        }
        if name == "session_hold_revision" {
            for old in [5, 4] {
                let reply = hold(
                    route,
                    SessionHoldRequest::new(false, old).with_reason("stale_reason"),
                )
                .await?;
                if reply != installed {
                    return Err(format!("revision {old} changed the hold: {reply:?}"));
                }
            }
        } else {
            let stranger = subject
                .session_route(
                    case.handle.inner(),
                    &session.name,
                    &subject.stranger_stamp(),
                )
                .await
                .map_err(|error| error.to_string())?;
            let reply = call(
                &stranger,
                ops::SESSION_HOLD,
                serde_json::json!({"on": false, "rev": 6}),
            )
            .await?;
            let error = expect_error("stranger session.hold", reply)?;
            expect_code("stranger session.hold", &error, "not_session_owner")?;
            let replayed = hold(route, SessionHoldRequest::new(true, 5)).await?;
            if replayed != installed {
                return Err(format!(
                    "the refused stranger changed the hold: {replayed:?}"
                ));
            }
        }
        return Ok(Ending::Passed);
    }

    let start_refused = name == "start_refused";
    let expected_error = if start_refused {
        let Some(error) = subject
            .stage_start_refusal(&session.name)
            .await
            .map_err(|error| error.to_string())?
        else {
            return Ok(Ending::Inapplicable(
                "adapter cannot arrange a pre-step refusal for the queued send".into(),
            ));
        };
        Some(error)
    } else {
        None
    };
    if let Err(error) = subject.hold_next_model_step(&session.name).await {
        if error.to_string() == NO_MODEL_HOLD {
            return Ok(Ending::Inapplicable(NO_MODEL_HOLD.into()));
        }
        return Err(error.to_string());
    }
    let first_id = case.mint.next("hold-first");
    let first = send(subject, route, &session.name, true, &first_id, None).await?;
    subject
        .await_model_step(&session.name)
        .await
        .map_err(|error| error.to_string())?;
    let first_run = wait_send_run(subject, route, case.declared, &first_id, &first).await?;
    let before = models(subject, &session.name).await?;
    let id = case.mint.next("hold-second");
    let joins = name == "session_hold_join";
    let reason = "quiet_hours";
    if joins {
        hold(route, SessionHoldRequest::new(true, 1).with_reason(reason)).await?;
    }
    let other = send(
        subject,
        route,
        &session.name,
        false,
        &id,
        joins.then_some("steer"),
    )
    .await?;
    if !joins && other.state != states::PENDING {
        return Err(format!("second send was not queued: {other:?}"));
    }
    if !joins && !start_refused {
        let sleeping = hold(route, SessionHoldRequest::new(true, 1).with_reason(reason)).await?;
        if sleeping.waiting != 1 {
            return Err(format!("hold waiting count is not one: {sleeping:?}"));
        }
    }
    subject
        .release_model_step(&session.name)
        .await
        .map_err(|error| error.to_string())?;
    // The queued run can already be the newest one when the first ends.
    // Poll the first by id so that the later run cannot hide its ending.
    wait_run_end(
        subject,
        route,
        &BTreeSet::from([Capability::RunOps]),
        None,
        &first.with_run_id(&first_run),
    )
    .await?;
    if !joins && !start_refused {
        require_sleep(
            &send_status(route, &id).await?,
            RunReason::from(reason.to_owned()),
        )?;
        if models(subject, &session.name).await? != before {
            return Err("a new model request started while the hold was on".into());
        }
        hold(route, SessionHoldRequest::new(false, 2)).await?;
    }
    let next = wait_started(subject, route, &id).await?;
    let run = next
        .run_id
        .as_deref()
        .ok_or_else(|| format!("send has no run: {next:?}"))?;
    let result = run_result(route, run).await?;
    if let Some(expected) = expected_error {
        if next.state != states::NOT_DELIVERED
            || next.reason.as_deref() != Some(REASON_START_REFUSED)
            || next.delivered.is_some()
            || run == first_run
            || result.run_state() != RunState::Error
            || !result.error.as_ref().is_some_and(|actual| {
                actual.class == expected.class && actual.provider_code == expected.provider_code
            })
            || models(subject, &session.name).await? != before
        {
            return Err(format!("pre-step refusal must be not_delivered with start_refused and its own error: {next:?}; {result:?}"));
        }
    } else if joins {
        if run != first_run
            || next.state == states::NOT_DELIVERED
            || holding(&read_all(route).await?.1, &id) != 1
        {
            return Err(format!(
                "steer did not join the already running turn: {next:?}"
            ));
        }
    } else {
        wait_run_end(subject, route, case.declared, Some(&first_run), &next).await?;
        if run == first_run || models(subject, &session.name).await? != before + 1 {
            return Err(format!(
                "queued send did not start its own model step on wake: {next:?}"
            ));
        }
    }
    Ok(Ending::Passed)
}

pub async fn restart<S: LlmRunnerSubject>(
    subject: &S,
    work_dir: &Path,
    declared: &BTreeSet<Capability>,
    mint: &Mint,
) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    if !subject.supports_session_hold_restart() {
        return Ok(Ending::Inapplicable(
            "adapter cannot restart with a held session".into(),
        ));
    }
    let root = work_dir.join("session-hold-restart");
    std::fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let session = mint.next("session-hold-restart");
    let handle = subject
        .spawn(&root)
        .await
        .map_err(|error| error.to_string())?;
    subject
        .install_script(&session, script(mint))
        .await
        .map_err(|error| error.to_string())?;
    let route = subject
        .session_route(&handle, &session, &subject.owner_stamp())
        .await
        .map_err(|error| error.to_string())?;
    let first_id = mint.next("hold-first");
    let first = send(subject, &route, &session, true, &first_id, None).await?;
    let first_run = wait_send_run(subject, &route, declared, &first_id, &first).await?;
    wait_run_end(
        subject,
        &route,
        declared,
        None,
        &first.with_run_id(&first_run),
    )
    .await?;
    let before = models(subject, &session).await?;
    hold(
        &route,
        SessionHoldRequest::new(true, 5).with_reason(reasons::AGENT_ASLEEP),
    )
    .await?;
    let id = mint.next("hold-restart-send");
    send(subject, &route, &session, false, &id, None).await?;
    require_sleep(&send_status(&route, &id).await?, RunReason::AgentAsleep)?;

    drop(route);
    drop(handle);
    let handle = subject
        .restart(&root)
        .await
        .map_err(|error| error.to_string())?;
    let route = subject
        .session_route(&handle, &session, &subject.owner_stamp())
        .await
        .map_err(|error| error.to_string())?;
    require_sleep(&send_status(&route, &id).await?, RunReason::AgentAsleep)?;
    let replayed = hold(&route, SessionHoldRequest::new(false, 5)).await?;
    if replayed
        != SessionHoldReply::new(
            SessionHoldState::new(true, 5).with_reason(reasons::AGENT_ASLEEP),
            1,
        )
        || models(subject, &session).await? != before
    {
        return Err(format!(
            "the hold or its waiting send did not survive restart: {replayed:?}"
        ));
    }
    hold(&route, SessionHoldRequest::new(false, 6)).await?;
    let next = wait_started(subject, &route, &id).await?;
    wait_run_end(subject, &route, declared, Some(&first_run), &next).await?;
    if next.run_id.as_deref().is_none_or(|run| run == first_run)
        || models(subject, &session).await? != before + 1
    {
        return Err(format!(
            "the recovered send did not start its own step after wake: {next:?}"
        ));
    }
    Ok(Ending::Passed)
}
