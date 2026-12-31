use std::{collections::BTreeSet, path::Path};

use cortexkit_role_harness::CrashDriver;
use cortexkit_role_llm_runner::{
    errors::SPEND_LIMIT_REACHED,
    ops,
    run::{states, RunResult},
    send::{SendReply, SendState, ON_SPEND_LIMIT_FIELD, REASON_SPEND_LIMIT_REACHED},
};
use serde_json::{json, Value};

use crate::{
    cases::{Case, Ending},
    drive::{
        call, decode, expect_ok, holding, read_all, require_send_run, result_marker, run_result,
        send_status, wait_send_run_after, Mint, MAX_POLLS,
    },
    on_spend_limit::limit_value,
    Capability, CardWithdrawalBudgetPeer, LlmRunnerSubject, RunnerRoute, Script, ScriptedPart,
    ScriptedTurn, ScriptedUsage,
};

pub(crate) const FIRST_STEP: &str = "spend_declined_first_step";
pub(crate) const RECEIPT: &str = "spend_declined_receipt";
pub(crate) const MID_RUN: &str = "spend_declined_mid_run";
pub(crate) const NEXT_SEND: &str = "spend_declined_next_send";
pub(crate) const OTHER_KEY: &str = "spend_declined_other_key";

type Check<T> = Result<T, String>;

struct RefusedSend {
    session: String,
    id: String,
    params: Value,
    detail: Value,
    /// The answer of `session.send_status` from before the decline, if the
    /// words already stood in the chat then.
    kept: Option<SendReply>,
    peer: CardWithdrawalBudgetPeer,
}

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    Ok(if exercise(case, name).await?.is_some() {
        Ending::Passed
    } else {
        no_peer()
    })
}

fn no_peer() -> Ending {
    Ending::Inapplicable("adapter cannot install the scripted budget owner".into())
}

async fn send<R: RunnerRoute>(route: &R, params: Value) -> Check<SendReply> {
    if params.get(ON_SPEND_LIMIT_FIELD).is_some() {
        return Err("the spending decline fixture must omit on_spend_limit".into());
    }
    decode(
        "session.send",
        expect_ok(
            "session.send",
            call(route, ops::SESSION_SEND, params).await?,
        )?,
    )
}

async fn exercise<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Option<RefusedSend>> {
    let mid_run = name == MID_RUN;
    let tool = case.mint.call("decline-finished-tool");
    let (text, marker) = case.mint.text("decline-finished-text");
    let later_tool = case.mint.call("decline-forbidden-tool");
    let turns = if mid_run {
        let mut first = ScriptedTurn::new(vec![text, ScriptedPart::ToolCall(tool.clone())]);
        first.usage = Some(ScriptedUsage::new(0, 0, 0, 0));
        vec![
            first,
            ScriptedTurn::new(vec![ScriptedPart::ToolCall(later_tool.clone())]),
        ]
    } else {
        vec![ScriptedTurn::new(vec![text])]
    };
    let session = case.open(name, Script { turns }).await?;
    let limit = limit_value(case.mint.next("decline-project"));
    let peer = CardWithdrawalBudgetPeer::declining(limit.clone(), mid_run);
    if !case
        .subject
        .install_card_withdrawal_budget_peer(&session.name, peer.clone())
        .await
        .map_err(|error| error.to_string())?
    {
        return Ok(None);
    }
    let id = case.mint.next("decline-send");
    let prompt = case.mint.next("decline-prompt");
    let params = case.params(&session, &prompt, &id, Some("queue"));
    let initial = send(&session.route, params.clone()).await?;
    let run = require_send_run(case.subject, &session.route, case.declared, &id, &initial).await?;
    check_pause(case.subject, &session.route, &run, &limit).await?;
    expect_models(case.subject, &session.name, usize::from(mid_run)).await?;
    let kept = if name == RECEIPT && in_chat(&session.route, &prompt).await? == 1 {
        Some(send_status(&session.route, &id).await?)
    } else {
        None
    };
    let times = usize::from(kept.is_some());
    if name == RECEIPT {
        check_in_chat(&session.route, &prompt, times).await?;
    }

    let next = if name == NEXT_SEND {
        let next_id = case.mint.next("next-send");
        let params = case.params(
            &session,
            &case.mint.next("next-prompt"),
            &next_id,
            Some("queue"),
        );
        let queued = send(&session.route, params).await?;
        if queued.send_state() != SendState::Pending || queued.delivered.is_some() {
            return Err(format!(
                "next send did not wait behind the paused run: {queued:?}"
            ));
        }
        Some((next_id, queued))
    } else {
        None
    };
    let card_request = peer.decline()?;
    let mut declined = limit;
    declined["reason"] = json!("declined");
    let ended = terminal(case.subject, &session.route, &run).await?;
    let detail = check_end(ended, &declined, mid_run, kept.is_some(), case.declared)?;

    if mid_run {
        let (_, messages) = read_all(&session.route).await?;
        if holding(&messages, &marker) != 1 || holding(&messages, &result_marker(&tool)) != 1 {
            return Err("the finished first step or its tool result was lost".into());
        }
        if case.subject.tool_invocations(&tool.arguments).await != 1
            || case.subject.tool_invocations(&later_tool.arguments).await != 0
        {
            return Err("a tool ran again or started after the decline".into());
        }
    }
    if name == RECEIPT {
        check_in_chat(&session.route, &prompt, times).await?;
    }
    if let Some((id, queued)) = &next {
        let next_run = wait_send_run_after(
            case.subject,
            &session.route,
            case.declared,
            id,
            queued,
            Some(&run),
        )
        .await
        .map_err(|why| format!("the queued send did not start after the decline: {why}"))?;
        if next_run == run
            || terminal(case.subject, &session.route, &next_run)
                .await?
                .state
                != states::COMPLETED
        {
            return Err("the queued send did not complete in its own run".into());
        }
    }
    expect_models(
        case.subject,
        &session.name,
        usize::from(mid_run || next.is_some()),
    )
    .await?;
    check_repeated_question(&peer, &card_request, next.is_some())?;
    Ok(Some(RefusedSend {
        session: session.name,
        id,
        params,
        detail,
        kept,
        peer,
    }))
}

async fn check_pause<S: LlmRunnerSubject<Route: RunnerRoute>>(
    subject: &S,
    route: &S::Route,
    run: &str,
    limit: &Value,
) -> Check<()> {
    for _ in 0..MAX_POLLS {
        let result = run_result(route, run).await?;
        if result.state == states::PAUSED && result.reason.as_deref() == Some("spend_limit") {
            let pending = result
                .spend_limit
                .ok_or("paused run has no spending limit")?;
            if pending.card_id.as_deref() != Some("open-card")
                || &serde_json::to_value(pending.limit).map_err(|e| e.to_string())? != limit
            {
                return Err("paused run did not carry the pending card and its limit".into());
            }
            return Ok(());
        }
        if result.run_state().is_terminal() {
            return Err(format!(
                "run ended before the person answered the card: {result:?}"
            ));
        }
        subject.pause().await;
    }
    Err("run did not pause for the spending card".into())
}

async fn terminal<S: LlmRunnerSubject<Route: RunnerRoute>>(
    subject: &S,
    route: &S::Route,
    run: &str,
) -> Check<RunResult> {
    for _ in 0..MAX_POLLS {
        let result = run_result(route, run).await?;
        if result.run_state().is_terminal() {
            return Ok(result);
        }
        subject.pause().await;
    }
    Err(format!(
        "run {run} did not end after the spending card was declined"
    ))
}

fn check_end(
    ended: RunResult,
    limit: &Value,
    mid_run: bool,
    words_in_chat: bool,
    declared: &BTreeSet<Capability>,
) -> Check<Value> {
    if ended.state != states::ERROR || ended.spend_limit.is_some() {
        return Err(format!(
            "the declined run did not end with an error: {ended:?}"
        ));
    }
    if ended.usage.is_some() != (mid_run && declared.contains(&Capability::RunUsage)) {
        return Err(format!(
            "wrong usage presence on the declined run: {:?}",
            ended.usage
        ));
    }
    let error = ended.error.ok_or("declined run omitted its error")?;
    if mid_run && error.nothing_ran {
        return Err("a run whose first step was answered says nothing_ran".into());
    }
    // The ordinary receipt doesn't say it, so only the run can.
    if words_in_chat && !error.nothing_ran {
        return Err("the words stand in the chat, but the run doesn't say nothing_ran".into());
    }
    if error.provider_code != SPEND_LIMIT_REACHED || error.cause.is_some() {
        return Err(format!(
            "expected spend_limit_reached with no cause: {error:?}"
        ));
    }
    let detail = error
        .detail
        .ok_or("declined run omitted its error detail")?;
    if detail.get("limit") != Some(limit) {
        return Err(format!(
            "declined run changed the budget owner's limit: {detail}"
        ));
    }
    Ok(detail)
}

fn check_repeated_question(
    peer: &CardWithdrawalBudgetPeer,
    card_request: &str,
    has_next: bool,
) -> Check<()> {
    let index = peer
        .declined_at()
        .ok_or("the runner did not recheck the declined card's request_id")?;
    let requests = peer.requests();
    let mut later = requests[index + 1..]
        .iter()
        .filter(|(method, _)| method == "budget.verdict")
        .map(|(_, params)| &params["request_id"]);
    if !has_next {
        if later.next().is_some() {
            return Err("the runner asked another budget question after the decline".into());
        }
    } else {
        let fresh = later
            .next()
            .ok_or("the next send did not ask a spending question")?;
        if fresh
            .as_str()
            .is_none_or(|id| id.is_empty() || id == card_request)
            || later.any(|id| id != fresh)
        {
            return Err("the next send did not use a fresh spending request_id".into());
        }
    }
    Ok(())
}

async fn expect_models<S: LlmRunnerSubject>(subject: &S, session: &str, count: usize) -> Check<()> {
    let actual = subject
        .model_invocations(session)
        .await
        .map_err(|e| e.to_string())?;
    if actual != count {
        return Err(format!(
            "expected {count} model requests, observed {actual}"
        ));
    }
    Ok(())
}

async fn in_chat<R: RunnerRoute>(route: &R, prompt: &str) -> Check<usize> {
    let (_, messages) = read_all(route).await?;
    Ok(holding(&messages, prompt))
}

async fn check_in_chat<R: RunnerRoute>(route: &R, prompt: &str, times: usize) -> Check<()> {
    let found = in_chat(route, prompt).await?;
    if found != times {
        return Err(format!(
            "expected the prompt {times} times in the transcript, found it {found} times"
        ));
    }
    Ok(())
}

async fn check_receipt<R: RunnerRoute>(route: &R, refused: &RefusedSend, when: &str) -> Check<()> {
    let status = send_status(route, &refused.id).await?;
    let replay = send(route, refused.params.clone()).await?;
    for (op, reply) in [
        ("session.send_status", &status),
        ("repeat session.send", &replay),
    ] {
        if let Some(kept) = &refused.kept {
            // The run moved on, so only what says where the words are stays the same.
            if reply.send_state() == SendState::NotDelivered
                || reply.reason.as_deref() == Some(REASON_SPEND_LIMIT_REACHED)
                || reply.detail.is_some()
                || (kept.delivered.is_some() && reply.delivered != kept.delivered)
            {
                return Err(format!(
                    "{op} {when} changed the receipt of words that stand in the chat: {reply:?}, before {kept:?}"
                ));
            }
            continue;
        }
        if reply.send_state() != SendState::NotDelivered
            || reply.reason.as_deref() != Some(REASON_SPEND_LIMIT_REACHED)
            || reply.delivered.is_some()
            || reply.detail.as_ref() != Some(&refused.detail)
        {
            return Err(format!(
                "{op} {when} did not preserve the not_delivered detail: {reply:?}"
            ));
        }
    }
    if replay != status {
        return Err(format!("send status and replay disagreed {when}"));
    }
    Ok(())
}

pub(crate) async fn receipt<S: LlmRunnerSubject<Route: RunnerRoute>>(
    subject: &S,
    driver: &mut CrashDriver<'_, S>,
    work_dir: &Path,
    declared: &BTreeSet<Capability>,
    mint: &Mint,
) -> Check<Ending> {
    let root = work_dir.join("spend-declined-receipt");
    let handle = driver.spawn(&root).await.map_err(|e| e.to_string())?;
    let Some(refused) = exercise(
        &Case {
            subject,
            handle: &handle,
            declared,
            mint,
        },
        RECEIPT,
    )
    .await?
    else {
        return Ok(no_peer());
    };
    let stamp = subject.owner_stamp();
    let route = subject
        .session_route(handle.inner(), &refused.session, &stamp)
        .await
        .map_err(|e| e.to_string())?;
    check_receipt(&route, &refused, "before restart").await?;
    drop(route);
    drop(handle);

    // Reopen the same state root instead of reading a receipt cached in the old process.
    let handle = subject
        .restart(&root)
        .await
        .map_err(|e| format!("restarting: {e}"))?;
    let route = subject
        .session_route(&handle, &refused.session, &stamp)
        .await
        .map_err(|e| e.to_string())?;
    check_receipt(&route, &refused, "after restart").await?;
    expect_models(subject, &refused.session, 0).await?;
    let index = refused
        .peer
        .declined_at()
        .ok_or("missing decline on receipt replay")?;
    if refused.peer.requests()[index + 1..]
        .iter()
        .any(|(op, _)| op == "budget.verdict")
    {
        return Err("receipt replay restarted spending checks for the declined send".into());
    }
    Ok(Ending::Passed)
}
