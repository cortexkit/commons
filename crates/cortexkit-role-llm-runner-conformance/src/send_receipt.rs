//! Turn receipts for plain `queue` sends, checked against `session.head`,
//! not against a run id supplied by the send or status reply under test.

use cortexkit_role_llm_runner::{
    ops,
    run::RunState,
    send::{DeliveredAs, SendReply, SendState},
};
use serde_json::{Map, Value};

use crate::{
    cases::{Case, Ending},
    drive::{decode, expect_ok, head, prepare_send, request, send_status, wait_run_end},
    route::RunnerRoute,
    send_helpers::send,
    subject::{LlmRunnerSubject, Script, ScriptedTurn},
};

/// CONTRACT.md §9 (3955–3960, 4143–4153), §9.2 (4270–4272), and §9.8
/// (6294–6303): a pending send with a submission id answers with a turn
/// receipt and that turn's run id after delivery, on both read paths.
pub(crate) async fn queued<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let subject = case.subject;
    let mut session = case
        .open(
            "queued-send-turn-receipt",
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![case.mint.text("opening-answer").0]),
                    ScriptedTurn::new(vec![case.mint.text("queued-answer").0]),
                ],
            },
        )
        .await?;
    if let Err(e) = subject.hold_next_model_step(&session.name).await {
        return Ok(Ending::Inapplicable(format!(
            "the adapter cannot hold a model step to queue behind: {e}"
        )));
    }
    let held = async {
        send(
            case,
            &mut session,
            None,
            &case.mint.next("opening"),
            &Map::new(),
        )
        .await?;
        let earlier_run = held_run(subject, &session.name, &session.route).await?;
        let send_id = case.mint.next("queued-send");
        let params = prepare_send(
            &session.route,
            case.params(&session, &case.mint.next("queued"), &send_id, Some("queue")),
        )
        .await?;
        let reply = send_exact(
            &session.route,
            "queued send while the first run is held",
            &params,
        )
        .await?;
        if SendState::parse(&reply.state) != SendState::Pending || reply.submission_id.is_none() {
            return Err(format!(
                "the queued send must answer pending with a submission_id: {reply:?}"
            ));
        }
        if reply
            .delivered
            .as_ref()
            .is_some_and(|receipt| matches!(receipt.r#as(), DeliveredAs::Step | DeliveredAs::Turn))
        {
            return Err(format!(
                "the pending send already claims delivery: {reply:?}"
            ));
        }
        // Hold the next answer before releasing the first so a receipt that
        // appears only at completion cannot pass the check.
        subject
            .hold_next_model_step(&session.name)
            .await
            .map_err(|e| format!("holding the queued turn's model step: {e}"))?;
        Ok((earlier_run, send_id, params))
    }
    .await;
    let released = subject.release_model_step(&session.name).await;
    let (earlier_run, send_id, params) = held?;
    released.map_err(|e| format!("releasing the first turn: {e}"))?;

    let checked = async {
        let run = held_run(subject, &session.name, &session.route).await?;
        if run == earlier_run {
            return Err(format!(
                "the queued send did not start its own run after {earlier_run}"
            ));
        }
        let status = send_status(&session.route, &send_id).await?;
        expect_queued_turn("session.send_status", &status, &run)?;
        let resent = send_exact(&session.route, "exact re-send", &params).await?;
        expect_queued_turn("exact re-send", &resent, &run)
    }
    .await;
    let released = subject.release_model_step(&session.name).await;
    checked?;
    released.map_err(|e| format!("releasing the queued turn: {e}"))?;
    Ok(Ending::Passed)
}

/// CONTRACT.md §9 (3955–3960, 4099–4103, 4111): the first reply's receipt is
/// optional, and a delivered turn's reference is its run id. A pending first
/// reply can be awaiting hand-over and is not an immediate start.
pub(crate) async fn immediate<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let mut session = case
        .open(
            "immediate-send-turn-receipt",
            Script {
                turns: vec![ScriptedTurn::new(vec![
                    case.mint.text("immediate-answer").0,
                ])],
            },
        )
        .await?;
    let reply = send(
        case,
        &mut session,
        None,
        &case.mint.next("immediate"),
        &Map::new(),
    )
    .await?;
    match SendState::parse(&reply.state) {
        SendState::Pending => {
            return Ok(Ending::Inapplicable(
                "the idle send answered pending rather than starting immediately".into(),
            ));
        }
        SendState::Active | SendState::Finished => {}
        _ => return Err(format!("the idle send did not start a run: {reply:?}")),
    }
    // The session has only one send. Its newest run is the one the send
    // started, even if the reply supplies no run id or the wrong one.
    let run = wait_run_end(
        case.subject,
        &session.route,
        case.declared,
        None,
        &SendReply::new(&reply.state),
    )
    .await?;
    if reply.delivered.is_some() {
        expect_turn("immediate send", &reply, &run.run_id)?;
    }
    Ok(Ending::Passed)
}

async fn send_exact<R: RunnerRoute>(
    route: &R,
    what: &str,
    params: &Value,
) -> Result<SendReply, String> {
    decode(
        what,
        expect_ok(
            what,
            request(route, ops::SESSION_SEND, params.clone()).await?,
        )?,
    )
}

async fn held_run<S: LlmRunnerSubject>(
    subject: &S,
    name: &str,
    route: &S::Route,
) -> Result<String, String>
where
    S::Route: RunnerRoute,
{
    subject
        .await_model_step(name)
        .await
        .map_err(|e| format!("waiting for the held model step: {e}"))?;
    head(route)
        .await?
        .last_run_state
        .filter(|run| RunState::parse(&run.state) == RunState::Active)
        .map(|run| run.run_id)
        .ok_or_else(|| "session.head has no active run while the model step is held".into())
}

fn expect_queued_turn(what: &str, reply: &SendReply, run: &str) -> Result<(), String> {
    if SendState::parse(&reply.state) == SendState::Pending || reply.run_id.as_deref() != Some(run)
    {
        return Err(format!(
            "{what} did not name the delivered run {run} in a non-pending reply: {reply:?}"
        ));
    }
    expect_turn(what, reply, run)
}

fn expect_turn(what: &str, reply: &SendReply, run: &str) -> Result<(), String> {
    if !reply.delivered.as_ref().is_some_and(|receipt| {
        receipt.r#as() == DeliveredAs::Turn && receipt.r#ref.as_deref() == Some(run)
    }) {
        return Err(format!(
            "{what} answered delivered {:?}; expected a turn receipt naming run {run}",
            reply.delivered
        ));
    }
    Ok(())
}
