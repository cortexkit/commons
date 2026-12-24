//! Turn receipts for queued sends and for sends that start a run right away,
//! checked against the run the suite observes (on `session.head`), not
//! against a run id supplied by the send or status reply under test; and the
//! steer receipt a list send gets only once a step carries it.

use cortexkit_role_llm_runner::{
    capabilities as groups,
    delivery_order::{modes, DeliveryOrder, Mode},
    describe::steer_receipt,
    ops,
    run::RunState,
    send::{Delivered, DeliveredAs, SendReply, SendState},
};
use serde_json::{Map, Value};

use crate::{
    cases::{Case, Ending},
    delivery_order::delivered_once,
    drive::{
        call, decode, expect_ok, head, prepare_send, read_all, request, send_status, wait_run_end,
    },
    route::RunnerRoute,
    send_helpers::{params, send, send_and_wait},
    step_ref::expect_steer_ref,
    subject::{Capability, LlmRunnerSubject, Script, ScriptedPart, ScriptedTurn},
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

/// CONTRACT.md §9, "An immediate start carries its receipt at once": a
/// plain send to an idle session answers `delivered: {as: turn, ref: R}`
/// with `run_id` R, on its own reply and on `session.send_status`, where R is
/// the run the send started. A pending first reply is awaiting hand-over and
/// is not an immediate start.
pub(crate) async fn immediate<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let session = case
        .open(
            "immediate-send-turn-receipt",
            Script {
                turns: vec![ScriptedTurn::new(vec![
                    case.mint.text("immediate-answer").0,
                ])],
            },
        )
        .await?;
    let send_id = case.mint.next("send");
    let params = prepare_send(
        &session.route,
        case.params(&session, &case.mint.next("immediate"), &send_id, None),
    )
    .await?;
    let reply = send_exact(&session.route, "a plain send to an idle session", &params).await?;
    expect_immediate_turn(
        case,
        &session.route,
        "a plain send to an idle session",
        &send_id,
        None,
        &reply,
    )
    .await
}

/// CONTRACT.md §9, "An immediate start carries its receipt at once": an
/// `interrupt` send to an idle session starts its run right away and answers
/// that run as its turn receipt, on its reply and on `session.send_status`.
pub(crate) async fn immediate_interrupt<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let mut session = case
        .open(
            "immediate-interrupt-turn-receipt",
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![case.mint.text("opening-answer").0]),
                    ScriptedTurn::new(vec![case.mint.text("interrupt-answer").0]),
                ],
            },
        )
        .await?;
    // A session is admitted by a queue send, so the interrupt is its second
    // send, made once the first run has ended.
    let opening = case.mint.next("opening");
    let before = send_and_wait(case, &mut session, None, &opening, &Map::new()).await?;
    let send_id = case.mint.next("send");
    let params = prepare_send(
        &session.route,
        case.params(
            &session,
            &case.mint.next("idle-interrupt"),
            &send_id,
            Some(groups::INTERRUPT),
        ),
    )
    .await?;
    let what = "an interrupt send to an idle session";
    let reply = send_exact(&session.route, what, &params).await?;
    expect_immediate_turn(case, &session.route, what, &send_id, Some(&before), &reply).await
}

/// CONTRACT.md §9, "An immediate start carries its receipt at once", and
/// §9.7: a `[steer, idle_start]` list sent to an idle session can only start
/// a run, so the runner chooses `idle_start` and answers that run as its turn
/// receipt, on its reply and on `session.send_status`.
pub(crate) async fn immediate_idle_start<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let mut session = case
        .open(
            "immediate-idle-start-turn-receipt",
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![case.mint.text("opening-answer").0]),
                    ScriptedTurn::new(vec![case.mint.text("idle-start-answer").0]),
                ],
            },
        )
        .await?;
    let opening = case.mint.next("opening");
    let before = send_and_wait(case, &mut session, None, &opening, &Map::new()).await?;
    let marker = case.mint.next("idle-start-list");
    let send_id = case.mint.next("send");
    let members = DeliveryOrder::new(vec![Mode::Steer, Mode::IdleStart]).to_send_members();
    let params = prepare_send(
        &session.route,
        params(case, &session, None, &marker, &send_id, &members),
    )
    .await?;
    let what = "a [steer, idle_start] list sent to an idle session";
    let reply = send_exact(&session.route, what, &params).await?;
    let ending =
        expect_immediate_turn(case, &session.route, what, &send_id, Some(&before), &reply).await?;
    if matches!(ending, Ending::Passed) {
        // The run must be the one the list started through idle_start.
        let (_, messages) = read_all(&session.route).await?;
        delivered_once(&messages, &marker, modes::IDLE_START)?;
    }
    Ok(ending)
}

/// CONTRACT.md §9, "An immediate start carries its receipt at once": the
/// contrast to the immediate starts. A `[steer, idle_start]` list sent while
/// a run waits on a held tool call joins that run as a steer. Until it
/// reaches a step, its reply and `session.send_status` carry no final
/// receipt: no `delivered` at all on a `guaranteed` runner, absent or
/// `pending` on a `confirm` one. Once the run's next step carried it, a
/// re-send and `session.send_status` answer `delivered: {as: step, ref}`,
/// `ref` the `mid` of the stored message, with `run_id` the joined run exactly
/// when the runner declares `run_ops`.
pub(crate) async fn steer_list_waits_for_step<S>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let subject = case.subject;
    let mut held = case.mint.call("waits-for-step-held");
    held.hold = true;
    let mut session = case
        .open(
            "steer-list-receipt-waits-for-step",
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![case.mint.text("opening-answer").0]),
                    ScriptedTurn::new(vec![ScriptedPart::ToolCall(held.clone())]),
                    ScriptedTurn::new(vec![case.mint.text("after-steer").0]),
                ],
            },
        )
        .await?;
    let confirm = case.checked_describe().await?.steer_receipt() == steer_receipt::CONFIRM;
    let opening = case.mint.next("opening");
    send_and_wait(case, &mut session, None, &opening, &Map::new()).await?;
    expect_ok(
        "the owner's turn with a held call",
        call(
            &session.route,
            ops::SESSION_SEND,
            params(
                case,
                &session,
                None,
                &case.mint.next("held-turn"),
                &case.mint.next("send"),
                &Map::new(),
            ),
        )
        .await?,
    )?;
    let marker = case.mint.next("steer-list");
    let send_id = case.mint.next("send");
    let members = DeliveryOrder::new(vec![Mode::Steer, Mode::IdleStart]).to_send_members();
    let send = prepare_send(
        &session.route,
        params(case, &session, None, &marker, &send_id, &members),
    )
    .await?;
    let early = async {
        subject
            .await_tool_call(&held.arguments)
            .await
            .map_err(|e| format!("waiting for the held call: {e}"))?;
        let joined = head(&session.route)
            .await?
            .last_run_state
            .filter(|run| RunState::parse(&run.state) == RunState::Active)
            .map(|run| run.run_id)
            .ok_or("session.head has no active run while a tool call is held")?;
        let what = "a [steer, idle_start] list sent while a run waits on a held call";
        let first = send_exact(&session.route, what, &send).await?;
        expect_not_yet(what, &first, confirm)?;
        if case.declared.contains(&Capability::SendStatus) {
            let status = send_status(&session.route, &send_id).await?;
            expect_not_yet(&format!("session.send_status of {what}"), &status, confirm)?;
        }
        Ok::<_, String>(joined)
    }
    .await;
    let released = subject
        .release_tool_call(&held.arguments)
        .await
        .map_err(|e| format!("releasing the held call: {e}"));
    let joined = early?;
    released?;
    wait_run_end(
        subject,
        &session.route,
        case.declared,
        None,
        &SendReply::new("active").with_run_id(&joined),
    )
    .await?;
    let (_, messages) = read_all(&session.route).await?;
    delivered_once(&messages, &marker, modes::STEER)?;
    let run_ops = case.declared.contains(&Capability::RunOps);
    let what = "a re-send of the list once a step carried it";
    let resent = send_exact(&session.route, what, &send).await?;
    expect_joined_step(what, &resent, &joined, run_ops)?;
    expect_steer_ref(what, &resent, &messages, &marker, Some(&joined))?;
    if case.declared.contains(&Capability::SendStatus) {
        let status = send_status(&session.route, &send_id).await?;
        let what = "session.send_status of the list once a step carried it";
        expect_joined_step(what, &status, &joined, run_ops)?;
        expect_steer_ref(what, &status, &messages, &marker, Some(&joined))?;
    }
    Ok(Ending::Passed)
}

/// Check the receipt of a send that should have started a run right away:
/// `reply` answered `send_id`, sent to a session whose newest run before it
/// was `before`. The run the suite then sees end is the one the send
/// started, found without trusting the run id either answer names.
async fn expect_immediate_turn<S>(
    case: &Case<'_, S>,
    route: &S::Route,
    what: &str,
    send_id: &str,
    before: Option<&str>,
    reply: &SendReply,
) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    match SendState::parse(&reply.state) {
        SendState::Pending => {
            return Ok(Ending::Inapplicable(format!(
                "{what} answered pending rather than starting a run right away"
            )));
        }
        SendState::Active | SendState::Finished => {}
        _ => return Err(format!("{what} did not start a run: {reply:?}")),
    }
    let status = if case.declared.contains(&Capability::SendStatus) {
        Some(send_status(route, send_id).await?)
    } else {
        None
    };
    let run = wait_run_end(
        case.subject,
        route,
        case.declared,
        before,
        &SendReply::new(&reply.state),
    )
    .await?;
    expect_started_turn(what, reply, &run.run_id)?;
    if let Some(status) = status {
        expect_started_turn(
            &format!("session.send_status of {what}"),
            &status,
            &run.run_id,
        )?;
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

/// `reply` answers a send that started run `run` right away: a turn receipt
/// naming that run, and `run_id` that same run.
fn expect_started_turn(what: &str, reply: &SendReply, run: &str) -> Result<(), String> {
    expect_turn(what, reply, run)?;
    if reply.run_id.as_deref() != Some(run) {
        return Err(format!(
            "{what} answered run_id {:?}; expected {run}, the run it started",
            reply.run_id
        ));
    }
    Ok(())
}

/// `reply` answers a steer that has not reached a step yet: no final
/// receipt. A `confirm` runner may say `pending`; a `guaranteed` runner
/// never answers `pending`, so it leaves `delivered` out.
fn expect_not_yet(what: &str, reply: &SendReply, confirm: bool) -> Result<(), String> {
    match reply.delivered.as_ref().map(Delivered::r#as) {
        None => Ok(()),
        Some(DeliveredAs::Pending) if confirm => Ok(()),
        Some(DeliveredAs::Pending) => Err(format!(
            "{what} answered delivered pending on a guaranteed runner, which never answers \
             pending"
        )),
        Some(_) => Err(format!(
            "{what} answered delivered {:?} before the steer reached a step: a send that joins \
             a running run carries no final receipt until a step carries it",
            reply.delivered
        )),
    }
}

/// `reply` answers a steer that a step of run `joined` carried:
/// `delivered: {as: step, ref}`, with `run_id` that run when the runner
/// declares `run_ops` and no `run_id` when it does not. [`expect_steer_ref`]
/// checks what `ref` names.
fn expect_joined_step(
    what: &str,
    reply: &SendReply,
    joined: &str,
    run_ops: bool,
) -> Result<(), String> {
    if !reply
        .delivered
        .as_ref()
        .is_some_and(|receipt| receipt.r#as() == DeliveredAs::Step && receipt.r#ref.is_some())
    {
        return Err(format!(
            "{what} answered delivered {:?}; expected a step receipt with a ref, since the \
             steer joined run {joined}",
            reply.delivered
        ));
    }
    let expected = run_ops.then_some(joined);
    if reply.run_id.as_deref() != expected {
        return Err(format!(
            "{what} answered run_id {:?}; expected {expected:?}: a step receipt names the \
             joined run exactly when the runner declares run_ops",
            reply.run_id
        ));
    }
    Ok(())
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
