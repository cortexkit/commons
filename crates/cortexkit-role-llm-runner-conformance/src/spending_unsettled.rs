use std::{collections::BTreeSet, path::Path};

use cortexkit_role_harness::CrashDriver;
use cortexkit_role_llm_runner::{
    awaits::{AwaitParty, RunAwaits},
    errors::SPENDING_UNSETTLED,
    ops,
    run::{RunReason, RunStatus},
    send::{SendReply, SendState},
};
use serde_json::json;

use crate::{
    cases::{Case, Ending, Session},
    drive::{
        call, decode, expect_ok, head, require_send_run, run_result, send_status, Mint, MAX_POLLS,
    },
    subject::{Capability, LlmRunnerSubject, Script, ScriptedTurn, SpendCheckActivity},
    RunnerRoute, SpendingUnsettledAnswer as Answer, SpendingUnsettledPoint as Point,
};

pub(crate) const CHOICE_RESTART: &str = "spending_unsettled_choice_restart";
const CHOICE: &str = "example-choice-for-first-account";
const BOUND_MS: u64 = 30_000;

async fn arm<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &str,
    point: Point,
    answer: Answer,
) -> Result<bool, String> {
    case.subject
        .prepare_spending_unsettled(session, point, answer)
        .await
        .map_err(|e| e.to_string())
}

async fn observations<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &str,
) -> Result<SpendCheckActivity, String> {
    case.subject
        .spend_check_activity(session)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("adapter supplies no spending activity".into())
}

async fn choices<S: LlmRunnerSubject>(
    subject: &S,
    session: &str,
) -> Result<Vec<Option<String>>, String> {
    subject
        .spending_unsettled_routing_choices(session)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("adapter supplies no routing choice journal".into())
}

async fn open<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Session<S::Route>, String> {
    case.open(
        name,
        Script {
            turns: vec![
                ScriptedTurn::new(vec![crate::ScriptedPart::ToolCall(
                    case.mint.call("check-the-budget"),
                )]),
                ScriptedTurn::new(vec![case.mint.text("finished-after-budget-check").0]),
            ],
        },
    )
    .await
}

async fn send<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    id: &str,
) -> Result<SendReply, String> {
    let reply = call(
        &session.route,
        ops::SESSION_SEND,
        case.params(session, &case.mint.next("prompt"), id, Some("queue")),
    )
    .await?;
    decode("session.send", expect_ok("session.send", reply)?)
}

fn wait(awaits: Option<&RunAwaits>) -> Result<&RunAwaits, String> {
    let wait = awaits.ok_or("missing spending wait")?;
    if wait.party != AwaitParty::Runner
        || wait.reason != Some(RunReason::SpendingUnsettled)
        || wait.deadline_ms != Some(wait.since_ms.saturating_add(BOUND_MS))
    {
        return Err(format!(
            "expected a 30-second runner-owned spending_unsettled wait: {wait:?}"
        ));
    }
    Ok(wait)
}

async fn paused<R: RunnerRoute>(route: &R, run: &str) -> Result<RunAwaits, String> {
    let status: RunStatus = decode(
        "run.status",
        expect_ok(
            "run.status",
            call(route, ops::RUN_STATUS, json!({"run_id": run})).await?,
        )?,
    )?;
    if status.state != "paused"
        || status.reason != Some(RunReason::SpendingUnsettled)
        || status.spend_limit.is_some()
    {
        return Err(format!(
            "expected a spending pause, not a limit: {status:?}"
        ));
    }
    let awaits = wait(status.awaits.as_ref())?;
    let snapshot = head(route)
        .await?
        .last_run_state
        .ok_or("head omitted paused run")?;
    if snapshot.run_id != run
        || snapshot.state != "paused"
        || snapshot.reason.as_deref() != Some(SPENDING_UNSETTLED)
        || snapshot.awaits.as_ref() != Some(awaits)
    {
        return Err(format!("head disagrees with run.status: {snapshot:?}"));
    }
    Ok(awaits.clone())
}

async fn advance<S: LlmRunnerSubject>(subject: &S, session: &str, ms: u64) -> Result<(), String> {
    subject
        .advance_retention_clock(session, ms)
        .await
        .map_err(|e| e.to_string())
}

async fn end<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    id: &str,
    steps: usize,
) -> Result<(), String> {
    for _ in 0..MAX_POLLS {
        let result = run_result(&session.route, id).await?;
        if result.run_state().is_terminal() {
            if result.state != "error"
                || !result
                    .error
                    .as_ref()
                    .is_some_and(|error| error.provider_code == SPENDING_UNSETTLED)
                || serde_json::to_string(&result)
                    .map_err(|e| e.to_string())?
                    .contains(CHOICE)
            {
                return Err(
                    "run did not end with spending_unsettled, or leaked the private choice".into(),
                );
            }
            if observations(case, &session.name).await?.model_targets.len() != steps {
                return Err(format!(
                    "run did not stop after exactly {steps} model steps"
                ));
            }
            return Ok(());
        }
        case.subject.pause().await;
    }
    Err("run did not end when its spending wait ended".into())
}

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    if name == "spending_unsettled_skips_cache_warmup" {
        return crate::keep_warm::run(case, name).await;
    }
    if case.subject.delivery_clock_now_ms().is_none() {
        return Ok(Ending::Inapplicable(
            "adapter supplies no controlled spending-check clock".into(),
        ));
    }
    let point = match name {
        "spending_unsettled_keeps_receipt" => Point::AfterReceipt,
        "spending_unsettled_new_send" | "spending_unsettled_survives_silence" => {
            Point::BeforeReceipt
        }
        _ => Point::BetweenSteps,
    };
    let first = match name {
        "spending_unsettled_missing_choice" => Answer::RoutingWait { choice: None },
        "spending_unsettled_rejected_choice" => Answer::RoutingWait {
            choice: Some(CHOICE.into()),
        },
        _ => Answer::Wait,
    };
    let routing = matches!(&first, Answer::RoutingWait { .. });
    let session = open(case, name).await?;
    if !arm(case, &session.name, point, first).await? {
        return Ok(Ending::Inapplicable(
            "adapter cannot drive the spending wait at this boundary".into(),
        ));
    }
    if routing
        && case
            .subject
            .spending_unsettled_routing_choices(&session.name)
            .await
            .map_err(|e| e.to_string())?
            .is_none()
    {
        return Ok(Ending::Inapplicable(
            "adapter supplies no routing choice journal".into(),
        ));
    }
    let id = case.mint.next("send");
    let reply = send(case, &session, &id).await?;
    if point == Point::BeforeReceipt {
        return undelivered(
            case,
            &session,
            &id,
            &reply,
            name == "spending_unsettled_survives_silence",
        )
        .await;
    }
    let run = require_send_run(case.subject, &session.route, case.declared, &id, &reply).await?;
    if name == "spending_unsettled_missing_choice" {
        if choices(case.subject, &session.name).await? != [None] {
            return Err("runner retried routing without a readable choice".into());
        }
        end(case, &session, &run, 1).await?;
        return Ok(Ending::Passed);
    }
    paused(&session.route, &run).await?;
    if name == "spending_unsettled_rejected_choice" {
        if !arm(case, &session.name, point, Answer::RoutingRejectsChoice).await? {
            return Err("adapter cannot make routing reject the choice member".into());
        }
        advance(case.subject, &session.name, 1_000).await?;
        if choices(case.subject, &session.name).await? != [None, Some(CHOICE.into())] {
            return Err("runner did not send the choice, or retried with it stripped".into());
        }
        end(case, &session, &run, 1).await?;
    } else if point == Point::AfterReceipt {
        let before = send_status(&session.route, &id).await?;
        if before.delivered.is_none() {
            return Err("the recorded send did not have an ordinary receipt".into());
        }
        advance(case.subject, &session.name, BOUND_MS).await?;
        end(case, &session, &run, 0).await?;
        let after = send_status(&session.route, &id).await?;
        if after.send_state() == SendState::NotDelivered
            || after.delivered != before.delivered
            || after.run_id != before.run_id
        {
            return Err("the deadline replaced the recorded send's ordinary receipt".into());
        }
    } else {
        resumes(case, &session, &run).await?;
    }
    Ok(Ending::Passed)
}

async fn undelivered<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    id: &str,
    reply: &SendReply,
    silence: bool,
) -> Result<Ending, String> {
    if reply.send_state() != SendState::Pending {
        return Err("a new send did not wait for the owner".into());
    }
    let first = wait(reply.send_awaits.as_ref())?;
    let mut elapsed = 0;
    if silence {
        let before = observations(case, &session.name).await?.spending_checks;
        if !arm(case, &session.name, Point::BeforeReceipt, Answer::Silent).await? {
            return Err("adapter cannot silence an armed spending dependency".into());
        }
        advance(case.subject, &session.name, 1_000).await?;
        elapsed = 1_000;
        let mut observed = false;
        for _ in 0..MAX_POLLS {
            if observations(case, &session.name).await?.spending_checks > before {
                observed = true;
                break;
            }
            case.subject.pause().await;
        }
        if !observed {
            return Err("no retry reached the spending dependency".into());
        }
        let after = send_status(&session.route, id).await?;
        if after.send_state() != SendState::Pending || after.send_awaits.as_ref() != Some(first) {
            return Err("silence moved the spending deadline or changed its reason".into());
        }
    }
    advance(case.subject, &session.name, BOUND_MS - elapsed - 1).await?;
    let before = send_status(&session.route, id).await?;
    if before.send_state() != SendState::Pending || before.send_awaits.as_ref() != Some(first) {
        return Err("the send changed before its original spending deadline".into());
    }
    advance(case.subject, &session.name, 1).await?;
    let finished = send_status(&session.route, id).await?;
    if finished.send_state() != SendState::NotDelivered
        || finished.reason.as_deref() != Some(SPENDING_UNSETTLED)
    {
        return Err(
            "a send that never reached the chat or host was not marked not_delivered".into(),
        );
    }
    if let Some(run) = &finished.run_id {
        end(case, session, run, 0).await?;
    } else if !observations(case, &session.name)
        .await?
        .model_targets
        .is_empty()
    {
        return Err("the undelivered send made a model request".into());
    }
    Ok(Ending::Passed)
}

async fn resumes<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    run: &str,
) -> Result<(), String> {
    let first = observations(case, &session.name).await?.model_targets;
    if first.len() != 1 {
        return Err("a spending pause did not follow exactly one model step".into());
    }
    if !arm(case, &session.name, Point::BetweenSteps, Answer::Allow).await? {
        return Err("adapter cannot allow spending after waiting".into());
    }
    advance(case.subject, &session.name, 1_000).await?;
    for _ in 0..MAX_POLLS {
        let result = run_result(&session.route, run).await?;
        if result.run_state().is_terminal() {
            let steps = observations(case, &session.name).await?.model_targets;
            if result.state != "completed" || steps != [first[0].clone(), first[0].clone()] {
                return Err(
                    "the run did not complete on the original account and model after allow".into(),
                );
            }
            return Ok(());
        }
        case.subject.pause().await;
    }
    Err("the run did not resume after allow".into())
}

pub(crate) async fn restart<S: LlmRunnerSubject<Route: RunnerRoute>>(
    subject: &S,
    driver: &mut CrashDriver<'_, S>,
    work_dir: &Path,
    declared: &BTreeSet<Capability>,
    mint: &Mint,
) -> Result<Ending, String> {
    if subject.delivery_clock_now_ms().is_none() {
        return Ok(Ending::Inapplicable(
            "adapter supplies no controlled spending-check clock".into(),
        ));
    }
    let root = work_dir.join(CHOICE_RESTART);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let handle = driver.spawn(&root).await.map_err(|e| e.to_string())?;
    let case = Case {
        subject,
        handle: &handle,
        declared,
        mint,
    };
    let session = open(&case, CHOICE_RESTART).await?;
    let point = Point::BetweenSteps;
    if !arm(
        &case,
        &session.name,
        point,
        Answer::RoutingWait {
            choice: Some(CHOICE.into()),
        },
    )
    .await?
        || subject
            .spending_unsettled_routing_choices(&session.name)
            .await
            .map_err(|e| e.to_string())?
            .is_none()
    {
        return Ok(Ending::Inapplicable(
            "adapter cannot drive and observe routing choices".into(),
        ));
    }
    let send_id = mint.next("send");
    let reply = send(&case, &session, &send_id).await?;
    let id = require_send_run(subject, &session.route, declared, &send_id, &reply).await?;
    let original = paused(&session.route, &id).await?;
    advance(subject, &session.name, 1_000).await?;
    let first_repeats = choices(subject, &session.name).await?;
    if first_repeats.len() < 2
        || first_repeats[0].is_some()
        || !first_repeats[1..]
            .iter()
            .all(|choice| choice.as_deref() == Some(CHOICE))
    {
        return Err("runner did not echo the first choice before restart".into());
    }
    let name = session.name;
    drop(session.route);
    drop(handle);
    let handle = subject.restart(&root).await.map_err(|e| e.to_string())?;
    let route = subject
        .session_route(&handle, &name, &subject.owner_stamp())
        .await
        .map_err(|e| e.to_string())?;
    if paused(&route, &id).await? != original {
        return Err("restart changed the original spending pause".into());
    }
    advance(subject, &name, 1_000).await?;
    let repeated = choices(subject, &name).await?;
    if repeated.len() <= first_repeats.len()
        || !repeated[first_repeats.len()..]
            .iter()
            .all(|choice| choice.as_deref() == Some(CHOICE))
    {
        return Err("runner did not echo the first choice after restart".into());
    }
    Ok(Ending::Passed)
}
