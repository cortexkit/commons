use std::time::Duration;

use cortexkit_role_llm_runner::{
    awaits::{AwaitParty, RunAwaits},
    errors::SPEND_CHECK_UNAVAILABLE,
    ops,
    run::{RunReason, RunStatus},
    send::{SendReply, SendState},
};
use serde_json::json;

use crate::{
    cases::{Case, Ending, Session},
    drive::{call, decode, expect_ok, head, require_send_run, run_result, send_status, MAX_POLLS},
    subject::{
        LlmRunnerSubject, Script, ScriptedPart, ScriptedTurn, SpendCheckActivity, SpendLimitPoint,
    },
    RunnerRoute,
};

const BOUND_MS: u64 = 60_000;
/// How long a runner may take to say that a new send waits for the check.
const WAIT_SHOWN: Duration = Duration::from_secs(10);
const NEW_SEND: &str = "spend_check_wait_new_send";
const RESUMES: &str = "spend_check_wait_resumes_on_same_account";
const NO_CARD: &str = "spend_check_wait_no_card";
const REFUSE: &str = "spend_check_wait_refuse_deadline";
const KEEP_CARD: &str = "spend_check_wait_keeps_limit_pause";

async fn activity<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Option<SpendCheckActivity>, String> {
    case.subject
        .spend_check_activity(name)
        .await
        .map_err(|e| format!("spend_check_activity: {e}"))
}

async fn set_outage<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
    point: Option<SpendLimitPoint>,
) -> Result<bool, String> {
    case.subject
        .prepare_spend_check_outage(name, point)
        .await
        .map_err(|e| format!("prepare_spend_check_outage: {e}"))
}

async fn status<R: RunnerRoute>(route: &R, run: &str) -> Result<RunStatus, String> {
    let reply = call(route, ops::RUN_STATUS, json!({"run_id":run})).await?;
    decode("run.status", expect_ok("run.status", reply)?)
}

async fn send<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    id: &str,
    refuse: bool,
) -> Result<SendReply, String> {
    let mut params = case.params(session, &case.mint.next("prompt"), id, Some("queue"));
    if refuse {
        params["on_spend_limit"] = json!("refuse");
    }
    let reply = call(&session.route, ops::SESSION_SEND, params).await?;
    decode("session.send", expect_ok("session.send", reply)?)
}

fn check_wait(awaits: Option<&RunAwaits>, bounded: bool) -> Result<(), String> {
    let wait = awaits.ok_or("missing spending check wait")?;
    if wait.party != AwaitParty::Runner || wait.reason != Some(RunReason::SpendCheck) {
        return Err(format!(
            "expected runner-owned spend_check wait, got {wait:?}"
        ));
    }
    if wait.deadline_ms != bounded.then(|| wait.since_ms.saturating_add(BOUND_MS)) {
        return Err(format!("wrong spending check deadline: {wait:?}"));
    }
    Ok(())
}

async fn advance<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &str,
    ms: u64,
) -> Result<(), String> {
    case.subject
        .advance_retention_clock(session, ms)
        .await
        .map_err(|e| format!("advancing spending wait clock: {e}"))
}

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let before_first = matches!(name, NEW_SEND | NO_CARD);
    let bounded = matches!(name, NEW_SEND | REFUSE);
    if bounded && case.subject.delivery_clock_now_ms().is_none() {
        return Ok(Ending::Inapplicable(
            "adapter supplies no controlled spending-check clock".into(),
        ));
    }
    let step = case.mint.call("spend-check-tool");
    let session = case
        .open(
            name,
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![ScriptedPart::ToolCall(step)]),
                    ScriptedTurn::new(vec![case.mint.text("spend-check-finished").0]),
                ],
            },
        )
        .await?;
    if activity(case, &session.name).await?.is_none() {
        return Ok(Ending::Inapplicable(
            "adapter supplies no spending check activity".into(),
        ));
    }
    let point = if before_first {
        SpendLimitPoint::BeforeFirstStep
    } else {
        SpendLimitPoint::AfterToolResults
    };
    if name == KEEP_CARD {
        return keep_card(case, &session).await;
    }
    if !set_outage(case, &session.name, Some(point)).await? {
        return Ok(Ending::Inapplicable(
            "adapter cannot drive a spending check outage".into(),
        ));
    }
    let send_id = case.mint.next("send");
    let reply = send(case, &session, &send_id, name == REFUSE).await?;
    let observed = if before_first {
        if reply.send_state() != SendState::Pending {
            return Err(format!(
                "new send should be pending during spending outage, got {reply:?}"
            ));
        }
        // A runner that has to start its program first answers before it knows
        // that the check doesn't come.
        let mut current = send_status(&session.route, &send_id).await?;
        let started = tokio::time::Instant::now();
        while reply.send_awaits.is_none()
            && current.send_awaits.is_none()
            && current.send_state() == SendState::Pending
            && started.elapsed() < WAIT_SHOWN
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
            current = send_status(&session.route, &send_id).await?;
        }
        check_wait(current.send_awaits.as_ref(), true)?;
        if current.send_state() != SendState::Pending
            || reply.send_awaits.is_some() && current.send_awaits != reply.send_awaits
        {
            return Err(format!(
                "send status lost its pending spend_check wait: {current:?}"
            ));
        }
        current
    } else {
        reply
    };
    if name == NO_CARD {
        let counts = activity(case, &session.name)
            .await?
            .ok_or("activity disappeared")?;
        if counts.spending_checks == 0 || counts.cards_requested != 0 {
            return Err(format!(
                "expected an unanswered check and no card request: {counts:?}"
            ));
        }
        return Ok(Ending::Passed);
    }
    if name == NEW_SEND {
        advance(case, &session.name, BOUND_MS - 1).await?;
        if send_status(&session.route, &send_id).await?.send_state() != SendState::Pending {
            return Err("send stopped before the 60-second bound".into());
        }
        advance(case, &session.name, 1).await?;
        let ended = send_status(&session.route, &send_id).await?;
        if ended.send_state() != SendState::NotDelivered
            || ended.reason.as_deref() != Some(SPEND_CHECK_UNAVAILABLE)
        {
            return Err(format!(
                "send did not end not_delivered with {SPEND_CHECK_UNAVAILABLE}: {ended:?}"
            ));
        }
        let id = ended
            .run_id
            .as_deref()
            .ok_or("undelivered send omitted run id")?;
        return check_end(case, &session, id, 0).await;
    }
    let run_id = require_send_run(
        case.subject,
        &session.route,
        case.declared,
        &send_id,
        &observed,
    )
    .await?;
    let paused = paused_status(case, &session, &run_id).await?;
    if paused.reason != Some(RunReason::SpendCheck) || paused.spend_limit.is_some() {
        return Err(format!(
            "expected spending check pause, not a limit: {paused:?}"
        ));
    }
    check_wait(paused.awaits.as_ref(), bounded)?;
    let snapshot = head(&session.route)
        .await?
        .last_run_state
        .ok_or("head omitted paused run")?;
    if snapshot.run_id != run_id
        || snapshot.state != paused.state
        || snapshot.reason.as_deref() != Some("spend_check")
        || snapshot.awaits != paused.awaits
    {
        return Err(format!("head disagrees with run.status: {snapshot:?}"));
    }
    let first = activity(case, &session.name)
        .await?
        .ok_or("activity disappeared")?
        .model_targets;
    if first.len() != 1 {
        return Err(format!(
            "pause must follow exactly one model step: {first:?}"
        ));
    }
    if name == REFUSE {
        advance(case, &session.name, BOUND_MS - 1).await?;
        if status(&session.route, &run_id).await?.state != "paused" {
            return Err("refuse run stopped before the 60-second bound".into());
        }
        advance(case, &session.name, 1).await?;
        return check_end(case, &session, &run_id, 1).await;
    }
    if name != RESUMES {
        return Err(format!("unknown spend check case {name}"));
    }
    if !set_outage(case, &session.name, None).await? {
        return Err(
            "adapter armed the outage but could not restore the spending dependency".into(),
        );
    }
    for _ in 0..MAX_POLLS {
        let current = run_result(&session.route, &run_id).await?;
        if current.run_state().is_terminal() {
            let steps = activity(case, &session.name)
                .await?
                .ok_or("activity disappeared")?
                .model_targets;
            if current.state != "completed" || steps != [first[0].clone(), first[0].clone()] {
                return Err(format!(
                    "run did not complete on the same account and model: {current:?}, {steps:?}"
                ));
            }
            return Ok(Ending::Passed);
        }
        case.subject.pause().await;
    }
    Err("run did not resume by itself after the spending check recovered".into())
}

async fn paused_status<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    id: &str,
) -> Result<RunStatus, String> {
    for _ in 0..MAX_POLLS {
        let current = status(&session.route, id).await?;
        if current.state == "paused" {
            return Ok(current);
        }
        if current.state == "error" || current.state == "completed" {
            return Err(format!("run ended instead of pausing: {current:?}"));
        }
        case.subject.pause().await;
    }
    Err("run did not pause for the spending check".into())
}

async fn check_end<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    id: &str,
    model_steps: usize,
) -> Result<Ending, String> {
    for _ in 0..MAX_POLLS {
        let result = run_result(&session.route, id).await?;
        if result.run_state().is_terminal() {
            if result.state != "error"
                || !result.error.as_ref().is_some_and(|error| {
                    error.provider_code == SPEND_CHECK_UNAVAILABLE && error.cause.is_none()
                })
            {
                return Err(format!(
                    "expected spend_check_unavailable run error without cause: {result:?}"
                ));
            }
            let counts = activity(case, &session.name)
                .await?
                .ok_or("activity disappeared")?;
            if counts.model_targets.len() != model_steps {
                return Err(format!(
                    "expected exactly {model_steps} model steps, got {counts:?}"
                ));
            }
            return Ok(Ending::Passed);
        }
        case.subject.pause().await;
    }
    Err("run stayed active past the 60-second bound".into())
}

async fn keep_card<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
) -> Result<Ending, String> {
    let limit = crate::on_spend_limit::limit_value(case.mint.next("project"));
    if !case
        .subject
        .prepare_spend_limit(&session.name, SpendLimitPoint::AfterToolResults, &limit)
        .await
        .map_err(|e| format!("prepare_spend_limit: {e}"))?
    {
        return Ok(Ending::Inapplicable(
            "adapter cannot drive a spending limit".into(),
        ));
    }
    let send_id = case.mint.next("send");
    let reply = send(case, session, &send_id, false).await?;
    let id = require_send_run(
        case.subject,
        &session.route,
        case.declared,
        &send_id,
        &reply,
    )
    .await?;
    let before = paused_status(case, session, &id).await?;
    if before.reason != Some(RunReason::SpendLimit)
        || before
            .spend_limit
            .as_ref()
            .and_then(|limit| limit.card_id.as_ref())
            .is_none()
    {
        return Err(format!(
            "expected an open card at the spending limit: {before:?}"
        ));
    }
    let checks = activity(case, &session.name)
        .await?
        .ok_or("activity disappeared")?
        .spending_checks;
    if !set_outage(case, &session.name, Some(SpendLimitPoint::AfterToolResults)).await? {
        return Ok(Ending::Inapplicable(
            "adapter cannot interrupt the card's outcome check".into(),
        ));
    }
    for _ in 0..MAX_POLLS {
        let counts = activity(case, &session.name)
            .await?
            .ok_or("activity disappeared")?;
        if counts.spending_checks > checks {
            let after = status(&session.route, &id).await?;
            if after.state != before.state
                || after.reason != before.reason
                || after.spend_limit != before.spend_limit
                || after.awaits != before.awaits
                || after.deadline_ms != before.deadline_ms
                || after.resume_not_before_ms != before.resume_not_before_ms
            {
                return Err(format!("unanswered outcome check changed the limit pause or its card: {before:?} -> {after:?}"));
            }
            return Ok(Ending::Passed);
        }
        case.subject.pause().await;
    }
    Ok(Ending::Inapplicable(
        "adapter could not observe an unanswered outcome check".into(),
    ))
}
