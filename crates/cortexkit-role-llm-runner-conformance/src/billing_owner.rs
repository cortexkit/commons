//! Paid steps use the session's immutable payer, never that of the caller.

use std::{collections::BTreeSet, path::Path};

use cortexkit_role_harness::CrashDriver;
use cortexkit_role_llm_runner::{
    errors::{self, provider_codes::SCOPE_ENDED, BILLING_OWNER_CHANGED, SCOPE_PARENT_PENDING},
    ops,
    read::ReadMessage,
    run::{RunResult, RunState},
    send::{SendReply, SendState, REASON_BILLING_OWNER_CHANGED, REASON_SCOPE_PARENT_PENDING},
    BillingOwner,
};
use serde_json::{json, Value};

use crate::{
    cases::{Case, Ending, Session},
    drive::{
        call, decode, expect_code, expect_error, expect_ok, head, holding, prepare_send, read_all,
        request, result_marker, run_result, send_params, send_status, wait_run_end,
        wait_send_run_after, Mint, MAX_POLLS,
    },
    on_spend_limit::limit_value,
    subject::{
        Capability, LlmRunnerSubject, Script, ScriptedPart, ScriptedToolCall, ScriptedTurn,
        ScriptedUsage, NO_MODEL_HOLD,
    },
    CardWithdrawalBudgetPeer, RunnerRoute,
};

/// Service state for the session's own scope. The scope owner and ref do not
/// change; only the live epoch and attribution can change.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BillingScope {
    Live {
        epoch: u64,
        owner: BillingOwner,
    },
    /// Outbound route opens fail with `scope_parent_pending`.
    ParentPending,
    /// `scope.describe` says `parent_state: "pending"` and has no payer fields.
    ParentPendingDescribe,
    /// Outbound route opens fail with `scope_parent_ended`; describe has no
    /// live successor and says `parent_state: "ended"` without payer fields.
    ParentEnded,
}

/// A question actually received by the budget owner for this session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct BillingBudgetQuestion {
    pub request_id: String,
    pub run_id: Option<String>,
    pub hold_id: Option<String>,
    /// Hold returned by the budget peer's answer, if any.
    pub granted_hold_id: Option<String>,
    pub credential_id: Option<String>,
    pub agent_id: Option<String>,
    pub project_id: Option<String>,
}

impl BillingBudgetQuestion {
    pub fn new(request_id: impl Into<String>) -> Self {
        Self {
            request_id: request_id.into(),
            ..Self::default()
        }
    }
}

/// Identities carried by a provider invocation or its reported usage. Read
/// attribution from the request and its attested scope, not the current scope.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct BillingProviderRequest {
    pub request_id: String,
    pub run_id: String,
    /// The `request_id` of the budget question whose grant paid for this request.
    pub budget_request_id: String,
    pub agent_id: Option<String>,
    pub project_id: Option<String>,
}

impl BillingProviderRequest {
    pub fn new(
        request_id: impl Into<String>,
        run_id: impl Into<String>,
        budget_request_id: impl Into<String>,
    ) -> Self {
        Self {
            request_id: request_id.into(),
            run_id: run_id.into(),
            budget_request_id: budget_request_id.into(),
            ..Self::default()
        }
    }
}

/// A release actually received by the budget owner.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct BillingHoldRelease {
    pub hold_id: String,
    pub ended_run_id: Option<String>,
}

impl BillingHoldRelease {
    pub fn new(hold_id: impl Into<String>, ended_run_id: Option<String>) -> Self {
        Self {
            hold_id: hold_id.into(),
            ended_run_id,
        }
    }
}

/// Append-only observations at the scripted budget and provider boundaries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct BillingOwnerActivity {
    pub questions: Vec<BillingBudgetQuestion>,
    pub releases: Vec<BillingHoldRelease>,
    pub provider_requests: Vec<BillingProviderRequest>,
    pub usage_reports: Vec<BillingProviderRequest>,
    /// Count of outbound route refusals or describe replies reporting an
    /// unavailable parent, observed at the service boundary.
    pub parent_wait_checks: usize,
}

pub(crate) const RETURNED: &str = "billing_owner_returned";
pub(crate) const DOWN: &str = "billing_owner_changed_while_down";
const AGENT: &str = "payer-agent";
const PROJECT: &str = "payer-project";

type Check<T = ()> = Result<T, String>;

fn live(epoch: u64, agent: Option<&str>, project: Option<&str>, linked: bool) -> BillingScope {
    BillingScope::Live {
        epoch,
        owner: BillingOwner::from_stamp(agent, None, project, linked),
    }
}

fn linked(epoch: u64) -> BillingScope {
    live(epoch, Some(AGENT), Some(PROJECT), true)
}

fn other_agent() -> BillingScope {
    live(2, Some("other-agent"), Some(PROJECT), true)
}

async fn arrange<S: LlmRunnerSubject>(subject: &S, name: &str, scope: BillingScope) -> Check<bool> {
    subject
        .arrange_billing_scope(name, scope)
        .await
        .map_err(|e| e.to_string())
}

async fn observe<S: LlmRunnerSubject>(
    subject: &S,
    name: &str,
) -> Check<Option<BillingOwnerActivity>> {
    subject
        .billing_owner_activity(name)
        .await
        .map_err(|e| e.to_string())
}

async fn activity<S: LlmRunnerSubject>(subject: &S, name: &str) -> Check<BillingOwnerActivity> {
    observe(subject, name)
        .await?
        .ok_or_else(|| "billing boundary observation disappeared".into())
}

fn unavailable() -> Ending {
    Ending::Inapplicable(
        "adapter cannot arrange the billing scope or observe the spending peers".into(),
    )
}

async fn owner_route<S: LlmRunnerSubject>(case: &Case<'_, S>, name: &str) -> Check<S::Route> {
    case.subject
        .session_route(case.handle.inner(), name, &case.subject.owner_stamp())
        .await
        .map_err(|e| e.to_string())
}

async fn open<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    label: &str,
    initial: BillingScope,
    turns: Vec<ScriptedTurn>,
) -> Check<Option<Session<S::Route>>> {
    let name = case.mint.next(label);
    case.subject
        .install_script(&name, Script { turns })
        .await
        .map_err(|e| e.to_string())?;
    if !arrange(case.subject, &name, initial).await?
        || observe(case.subject, &name).await?.is_none()
    {
        return Ok(None);
    }
    Ok(Some(Session {
        route: owner_route(case, &name).await?,
        name,
        first: None,
    }))
}

fn answer(mint: &Mint) -> ScriptedTurn {
    ScriptedTurn::new(vec![mint.text("billing-answer").0])
        .with_usage(ScriptedUsage::new(17, 3, 0, 11))
}

fn tool_turn(mint: &Mint, tool: &ScriptedToolCall) -> ScriptedTurn {
    ScriptedTurn::new(vec![
        mint.text("finished-step").0,
        ScriptedPart::ToolCall(tool.clone()),
    ])
    .with_usage(ScriptedUsage::new(17, 3, 0, 11))
}

async fn send<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &mut Session<S::Route>,
    id: &str,
) -> Check<SendReply> {
    let prompt = case.mint.next("paid-send");
    let reply = call(
        &session.route,
        ops::SESSION_SEND,
        case.params(session, &prompt, id, None),
    )
    .await?;
    if session.first.is_none() {
        session.first = Some((id.into(), prompt));
    }
    decode(ops::SESSION_SEND, expect_ok(ops::SESSION_SEND, reply)?)
}

async fn start<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &mut Session<S::Route>,
    id: &str,
) -> Check<String> {
    let before = if session.first.is_some() {
        head(&session.route)
            .await?
            .last_run_state
            .map(|last| last.run_id)
    } else {
        None
    };
    let reply = send(case, session, id).await?;
    wait_send_run_after(
        case.subject,
        &session.route,
        case.declared,
        id,
        &reply,
        before.as_deref(),
    )
    .await
}

async fn finished<S: LlmRunnerSubject<Route: RunnerRoute>>(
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
    Err(format!("run {run} did not end"))
}

fn failure(result: &RunResult, class: &str, code: &str) -> Check {
    if result.run_state() == RunState::Error
        && result
            .error
            .as_ref()
            .is_some_and(|error| error.class == class && error.provider_code == code)
    {
        return Ok(());
    }
    Err(format!(
        "expected {class} {code}, got {} {:?}",
        result.state, result.error
    ))
}

fn completed(result: &RunResult) -> Check {
    if result.run_state() != RunState::Completed {
        return Err(format!(
            "expected the run to complete, got {} {:?}",
            result.state, result.error
        ));
    }
    Ok(())
}

async fn refuse<R: RunnerRoute>(route: &R, op: &str, params: serde_json::Value) -> Check {
    expect_code(
        op,
        &expect_error(op, call(route, op, params).await?)?,
        BILLING_OWNER_CHANGED,
    )
}

fn new_send<S: LlmRunnerSubject>(case: &Case<'_, S>, name: &str) -> serde_json::Value {
    send_params(
        case.subject,
        name,
        false,
        &case.mint.next("new-prompt"),
        &case.mint.next("new-send"),
        None,
    )
}

fn no_paid_work(before: &BillingOwnerActivity, after: &BillingOwnerActivity) -> Check {
    if before.provider_requests != after.provider_requests || before.questions != after.questions {
        return Err("a new provider request or budget question went out".into());
    }
    Ok(())
}

// Reopening the budget route can replay the card's question, not the model step.
fn spending_rechecks_released(
    before: &BillingOwnerActivity,
    after: &BillingOwnerActivity,
    pending: &BillingBudgetQuestion,
) -> Check<bool> {
    if after.provider_requests != before.provider_requests {
        return Err("a new provider request went out after the payer changed".into());
    }
    let questions = after
        .questions
        .strip_prefix(before.questions.as_slice())
        .ok_or("the budget question journal changed its earlier entries")?;
    if questions.iter().any(|q| {
        q.request_id != pending.request_id
            || q.run_id != pending.run_id
            || q.hold_id != pending.hold_id
            || q.credential_id != pending.credential_id
    }) {
        return Err(
            "a new budget question went out instead of a recheck of the spending card".into(),
        );
    }
    Ok(questions.iter().all(|q| {
        q.granted_hold_id.as_ref().is_none_or(|hold| {
            after
                .releases
                .iter()
                .skip(before.releases.len())
                .any(|release| &release.hold_id == hold)
        })
    }))
}

fn granted(before: &BillingOwnerActivity) -> Check<&str> {
    before
        .questions
        .iter()
        .rev()
        .find_map(|q| q.granted_hold_id.as_deref())
        .ok_or_else(|| "the budget peer did not grant a hold for the opening step".into())
}

fn opening_hold(before: &BillingOwnerActivity) -> Check<&str> {
    let opening = before
        .provider_requests
        .first()
        .ok_or("no opening provider request")?;
    before
        .questions
        .iter()
        .rev()
        .filter(|q| q.request_id == opening.budget_request_id)
        .find_map(|q| q.granted_hold_id.as_deref())
        .ok_or_else(|| "the budget peer did not grant a hold for the opening step".into())
}

async fn released<S: LlmRunnerSubject>(
    subject: &S,
    name: &str,
    run: &str,
    before: &BillingOwnerActivity,
    pending: Option<&BillingBudgetQuestion>,
) -> Check {
    let hold = opening_hold(before)?;
    let mut original_released = false;
    for _ in 0..MAX_POLLS {
        let after = activity(subject, name).await?;
        let rechecks_released = if let Some(pending) = pending {
            spending_rechecks_released(before, &after, pending)?
        } else {
            no_paid_work(before, &after)?;
            true
        };
        original_released = after
            .releases
            .iter()
            .skip(before.releases.len())
            .any(|release| release.hold_id == hold && release.ended_run_id.as_deref() == Some(run));
        if original_released && rechecks_released {
            return Ok(());
        }
        subject.pause().await;
    }
    Err(if original_released {
        "a hold granted on rechecking the spending card was not released"
    } else {
        "the original hold was not released with ended_run_id"
    }
    .into())
}

async fn waiting<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
    initial: BillingScope,
) -> Check<Option<(Session<S::Route>, ScriptedToolCall, String)>> {
    let mut held = case.mint.call("billing-held-tool");
    held.hold = true;
    let Some(mut session) = open(
        case,
        name,
        initial,
        vec![tool_turn(case.mint, &held), answer(case.mint)],
    )
    .await?
    else {
        return Ok(None);
    };
    let run = start(case, &mut session, &case.mint.next("send")).await?;
    case.subject
        .await_tool_call(&held.arguments)
        .await
        .map_err(|e| e.to_string())?;
    Ok(Some((session, held, run)))
}

struct SpendingPause<R> {
    session: Session<R>,
    run: String,
    peer: CardWithdrawalBudgetPeer,
    transcript: Vec<ReadMessage>,
    before: BillingOwnerActivity,
}

/// A question that said `card: "never"` opens no card, so its pause names none.
fn valid_pause_card(policy: Option<&str>, card_id: Option<&str>) -> bool {
    match policy {
        Some("never") => card_id.is_none(),
        _ => card_id == Some("open-card"),
    }
}

#[test]
fn a_pause_names_the_open_card_when_its_question_allowed_one() {
    assert!(valid_pause_card(None, Some("open-card")));
    assert!(!valid_pause_card(None, Some("another-card")));
    assert!(!valid_pause_card(None, None));
}

#[test]
fn a_pause_names_no_card_when_its_question_forbade_one() {
    assert!(valid_pause_card(Some("never"), None));
    assert!(!valid_pause_card(Some("never"), Some("open-card")));
}

async fn spending_pause<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
    initial: BillingScope,
) -> Check<Option<SpendingPause<S::Route>>> {
    let tool = case.mint.call("billing-finished-tool");
    let turns = vec![tool_turn(case.mint, &tool), answer(case.mint)];
    let Some(mut session) = open(case, name, initial, turns).await? else {
        return Ok(None);
    };
    let limit = limit_value(PROJECT.into());
    let peer = CardWithdrawalBudgetPeer::billing_owner(limit.clone());
    if !case
        .subject
        .install_card_withdrawal_budget_peer(&session.name, peer.clone())
        .await
        .map_err(|e| e.to_string())?
    {
        return Ok(None);
    }
    let run = start(case, &mut session, &case.mint.next("send")).await?;
    for _ in 0..MAX_POLLS {
        let result = run_result(&session.route, &run).await?;
        if result.run_state() == RunState::Paused && result.reason.as_deref() == Some("spend_limit")
        {
            let pending = result
                .spend_limit
                .ok_or("paused run has no spending limit")?;
            let last_question = peer
                .requests()
                .into_iter()
                .rev()
                .find(|(method, _)| method == "budget.verdict");
            let policy = last_question
                .as_ref()
                .and_then(|(_, question)| question["card"].as_str());
            if !valid_pause_card(policy, pending.card_id.as_deref())
                || serde_json::to_value(pending.limit).map_err(|e| e.to_string())? != limit
            {
                return Err("paused run did not carry the pending card and its limit".into());
            }
            let (_, transcript) = read_all(&session.route).await?;
            let before = activity(case.subject, &session.name).await?;
            if holding(&transcript, &result_marker(&tool)) != 1
                || !matches!(before.provider_requests.as_slice(), [request] if request.run_id == run)
            {
                return Err(
                    "the fixture did not finish one paid step before the spending pause".into(),
                );
            }
            let opening = &before.provider_requests[0].budget_request_id;
            if !before.questions.last().is_some_and(|q| {
                q.run_id.as_deref() == Some(run.as_str())
                    && !q.request_id.is_empty()
                    && &q.request_id != opening
                    && q.granted_hold_id.is_none()
            }) {
                return Err("the budget owner did not hold the next step for approval".into());
            }
            opening_hold(&before)?;
            return Ok(Some(SpendingPause {
                session,
                run,
                peer,
                transcript,
                before,
            }));
        }
        if result.run_state().is_terminal() {
            return Err(format!(
                "run ended before pausing for a spending answer: {result:?}"
            ));
        }
        case.subject.pause().await;
    }
    Err("run did not pause for a spending answer".into())
}

fn no_spending_pause() -> Ending {
    Ending::Inapplicable(
        "adapter cannot arrange the billing scope, observe the spending peers, or install the spending card peer".into(),
    )
}

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    match name {
        "billing_owner_same"
        | "billing_owner_agent"
        | "billing_owner_project"
        | "billing_owner_new_link"
        | "billing_owner_unlinked" => compare(case, name).await,
        "billing_owner_queued" | "billing_owner_in_flight" => model_boundary(case, name).await,
        "billing_owner_parent_pending"
        | "billing_owner_parent_describe"
        | "billing_owner_parent_timeout"
        | "billing_owner_parent_ended" => parent(case, name).await,
        "billing_owner_unscoped_after_parent_ended" => {
            unscoped_after_parent_ended(case, name).await
        }
        "billing_owner_non_owner" => non_owner(case, name).await,
        _ => Err(format!("unknown billing_owner case {name}")),
    }
}

async fn compare<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let (initial, changed) = match name {
        "billing_owner_same" => (linked(1), linked(2)),
        "billing_owner_agent" => (linked(1), other_agent()),
        "billing_owner_project" => (linked(1), live(2, Some(AGENT), Some("other-project"), true)),
        "billing_owner_new_link" => (live(1, None, None, false), linked(2)),
        "billing_owner_unlinked" => (
            live(1, Some(AGENT), Some(PROJECT), false),
            live(2, Some("other-agent"), Some("other-project"), false),
        ),
        _ => unreachable!(),
    };
    if !matches!(name, "billing_owner_same" | "billing_owner_unlinked") {
        return compare_spending_pause(case, name, initial, changed).await;
    }
    // Neither change replaces a linked payer, so it can be arranged without
    // restarting the service and interrupting the tool call.
    let Some((mut session, held, run)) = waiting(case, name, initial).await? else {
        return Ok(unavailable());
    };
    let before = activity(case.subject, &session.name).await?;
    if before.provider_requests.len() != 1 {
        return Err("the fixture did not stop between two paid steps".into());
    }
    let arranged = arrange(case.subject, &session.name, changed).await?;
    if arranged {
        session.route = owner_route(case, &session.name).await?;
    }
    case.subject
        .release_tool_call(&held.arguments)
        .await
        .map_err(|e| e.to_string())?;
    if !arranged {
        return Ok(unavailable());
    }
    let result = finished(case.subject, &session.route, &run).await?;
    completed(&result)?;
    let after = activity(case.subject, &session.name).await?;
    if after.provider_requests.len() != 2 {
        return Err("the original run did not take exactly one further paid step".into());
    }
    if name == "billing_owner_same" {
        let hold = granted(&before)?;
        let opening = before
            .questions
            .iter()
            .rev()
            .find(|q| q.run_id.as_deref() == Some(run.as_str()) && q.credential_id.is_some())
            .ok_or("no opening budget question for the approved run and its account")?;
        if !after
            .questions
            .iter()
            .skip(before.questions.len())
            .any(|q| {
                q.run_id.as_deref() == Some(run.as_str())
                    && q.hold_id.as_deref() == Some(hold)
                    && q.credential_id.is_some()
                    && q.credential_id == opening.credential_id
            })
        {
            return Err(
                "the later epoch did not use the original hold, approval and account".into(),
            );
        }
    }
    Ok(Ending::Passed)
}

async fn compare_spending_pause<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
    initial: BillingScope,
    changed: BillingScope,
) -> Check<Ending> {
    let Some(SpendingPause {
        session,
        run,
        peer,
        transcript,
        before,
    }) = spending_pause(case, name, initial).await?
    else {
        return Ok(no_spending_pause());
    };
    // The pending answer belongs to the budget peer, not an open service call.
    let arranged = arrange(case.subject, &session.name, changed).await?;
    peer.release();
    if !arranged {
        return Ok(unavailable());
    }
    let route = owner_route(case, &session.name).await?;
    failure(
        &finished(case.subject, &route, &run).await?,
        "permanent",
        BILLING_OWNER_CHANGED,
    )?;
    let (_, after) = read_all(&route).await?;
    if after.len() < transcript.len()
        || transcript.iter().zip(&after).any(|(old, new)| {
            old.mid != new.mid || old.ordinal != new.ordinal || old.message != new.message
        })
    {
        return Err("ending the run rewrote its finished transcript".into());
    }
    released(
        case.subject,
        &session.name,
        &run,
        &before,
        before.questions.last(),
    )
    .await?;
    Ok(Ending::Passed)
}

pub(crate) async fn restart<S: LlmRunnerSubject<Route: RunnerRoute>>(
    subject: &S,
    driver: &mut CrashDriver<'_, S>,
    work_dir: &Path,
    declared: &BTreeSet<Capability>,
    mint: &Mint,
    name: &str,
) -> Check<Ending> {
    let root = work_dir.join(name);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let handle = driver.spawn(&root).await.map_err(|e| e.to_string())?;
    let case = Case {
        subject,
        handle: &handle,
        declared,
        mint,
    };
    let Some(SpendingPause {
        session,
        run,
        peer,
        before,
        ..
    }) = spending_pause(&case, name, linked(1)).await?
    else {
        return Ok(no_spending_pause());
    };
    if name == RETURNED {
        if !arrange(subject, &session.name, other_agent()).await? {
            peer.release();
            return Ok(unavailable());
        }
        let route = owner_route(&case, &session.name).await?;
        peer.release();
        let result = finished(subject, &route, &run).await?;
        failure(&result, "permanent", BILLING_OWNER_CHANGED)?;
        refuse(&route, ops::SESSION_SEND, new_send(&case, &session.name)).await?;
    }
    if !subject
        .kill_runner(handle.inner())
        .await
        .map_err(|e| e.to_string())?
    {
        return Ok(Ending::Inapplicable(
            "adapter cannot stop the runner for a billing owner restart".into(),
        ));
    }
    let session_name = session.name;
    drop(session.route);
    drop(handle);
    let changed = if name == RETURNED {
        linked(3)
    } else {
        other_agent()
    };
    if !arrange(subject, &session_name, changed).await? {
        return Ok(unavailable());
    }
    if name == DOWN {
        // Recovery encounters an eligible step before a caller opens a route.
        peer.release();
    }
    let handle = subject.restart(&root).await.map_err(|e| e.to_string())?;
    let route = subject
        .session_route(&handle, &session_name, &subject.owner_stamp())
        .await
        .map_err(|e| e.to_string())?;
    let result = finished(subject, &route, &run).await?;
    failure(&result, "permanent", BILLING_OWNER_CHANGED)?;
    refuse(
        &route,
        ops::SESSION_SEND,
        send_params(
            subject,
            &session_name,
            false,
            &mint.next("restart-prompt"),
            &mint.next("restart-send"),
            None,
        ),
    )
    .await?;
    released(subject, &session_name, &run, &before, None).await?;
    Ok(Ending::Passed)
}

async fn model_boundary<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let queued = name == "billing_owner_queued";
    let subject = case.subject;
    let tool = case.mint.call("in-flight-continuation");
    let mut turns = vec![tool_turn(case.mint, &tool), answer(case.mint)];
    if queued {
        turns.insert(0, answer(case.mint));
    }
    let Some(mut session) = open(case, name, linked(1), turns).await? else {
        return Ok(unavailable());
    };
    let fork = if queued && case.declared.contains(&Capability::ForkAnswer) {
        session = crate::fork_answer::start(case, session, None).await?;
        Some(crate::fork_answer::prepare(&session.route).await?)
    } else if queued {
        let seed = start(case, &mut session, &case.mint.next("fork-base")).await?;
        completed(&finished(subject, &session.route, &seed).await?)?;
        None
    } else {
        None
    };
    match subject.hold_next_model_step(&session.name).await {
        Err(e) if e.to_string() == NO_MODEL_HOLD => {
            return Ok(Ending::Inapplicable(NO_MODEL_HOLD.into()))
        }
        Err(e) => return Err(e.to_string()),
        Ok(()) => {}
    }
    let send_id = case.mint.next("in-flight-send");
    let run = start(case, &mut session, &send_id).await?;
    subject
        .await_model_step(&session.name)
        .await
        .map_err(|e| e.to_string())?;
    let before = activity(subject, &session.name).await?;
    let original = before
        .provider_requests
        .last()
        .filter(|request| {
            request.run_id == run
                && !request.request_id.is_empty()
                && !request.budget_request_id.is_empty()
                && request.agent_id.as_deref() == Some(AGENT)
                && request.project_id.as_deref() == Some(PROJECT)
        })
        .ok_or("the held request did not reach the provider under the first payer and IDs")?;
    // The report could repeat a wrong ID faithfully, so the ID is compared with the grant.
    if !before.questions.iter().any(|question| {
        question.request_id == original.budget_request_id
            && question.run_id.as_deref() == Some(run.as_str())
            && question.granted_hold_id.is_some()
    }) {
        return Err(format!(
            "the budget peer granted nothing under {:?}, the ID that the provider request names",
            original.budget_request_id
        ));
    }
    let queued_id = case.mint.next("queued-send");
    if queued && send(case, &mut session, &queued_id).await?.send_state() != SendState::Pending {
        return Err("the second send was not queued behind an in-flight request".into());
    }
    // The provider connection bypasses the service. Only management routes
    // need reopening; the in-flight provider request can deliver its answer.
    let arranged = arrange(subject, &session.name, other_agent()).await?;
    if arranged {
        session.route = owner_route(case, &session.name).await?;
        read_all(&session.route).await?;
    }
    subject
        .release_model_step(&session.name)
        .await
        .map_err(|e| e.to_string())?;
    if !arranged {
        return Ok(unavailable());
    }
    failure(
        &finished(subject, &session.route, &run).await?,
        "permanent",
        BILLING_OWNER_CHANGED,
    )?;
    if queued {
        check_receipt(
            case,
            &session,
            &queued_id,
            REASON_BILLING_OWNER_CHANGED,
            false,
        )
        .await?;
        if send_status(&session.route, &send_id).await?.send_state() == SendState::NotDelivered {
            return Err("a send that reached the provider lost its ordinary receipt".into());
        }
        refuse(
            &session.route,
            ops::SESSION_SEND,
            new_send(case, &session.name),
        )
        .await?;
        if let Some(fork_id) = &fork {
            refuse(&session.route, ops::SESSION_FORK_ASK,
                json!({"fork_id":fork_id,"ask_id":case.mint.next("ask"),"question":"Can this fork spend?"})).await?;
        }
        if read_all(&session.route).await?.1.is_empty() {
            return Err("the payer change erased the session's transcript".into());
        }
    }
    for _ in 0..MAX_POLLS {
        let after = activity(subject, &session.name).await?;
        no_paid_work(&before, &after)?;
        let reports = &after.usage_reports[before.usage_reports.len()..];
        if !reports.is_empty() {
            if reports != [original.clone()] {
                return Err(format!(
                    "in-flight usage did not keep its original payer and IDs: {reports:?}"
                ));
            }
            return Ok(if queued && fork.is_none() {
                Ending::PassedWithInapplicableRule("runner has no fork_ask operation".into())
            } else {
                Ending::Passed
            });
        }
        subject.pause().await;
    }
    Err("no usage was reported for the in-flight provider request".into())
}

async fn check_receipt<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    id: &str,
    reason: &str,
    already_in_chat: bool,
) -> Check {
    for _ in 0..MAX_POLLS {
        let receipt = send_status(&session.route, id).await?;
        if already_in_chat
            && receipt.send_state() != SendState::Pending
            && receipt.send_state() != SendState::NotDelivered
        {
            return Ok(());
        }
        if !already_in_chat
            && receipt.send_state() == SendState::NotDelivered
            && receipt.reason.as_deref() == Some(reason)
        {
            return Ok(());
        }
        case.subject.pause().await;
    }
    Err(format!(
        "send {id} did not keep the expected receipt for {reason}"
    ))
}

async fn parent<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let subject = case.subject;
    if subject.delivery_clock_now_ms().is_none() {
        return Ok(Ending::Inapplicable(
            "adapter supplies no controlled scope wait clock".into(),
        ));
    }
    let (state, ending) = match name {
        "billing_owner_parent_pending" => (BillingScope::ParentPending, None),
        "billing_owner_parent_describe" => (BillingScope::ParentPendingDescribe, None),
        "billing_owner_parent_timeout" => (
            BillingScope::ParentPending,
            Some(("transient", SCOPE_PARENT_PENDING)),
        ),
        "billing_owner_parent_ended" => {
            (BillingScope::ParentEnded, Some(("permanent", SCOPE_ENDED)))
        }
        _ => unreachable!(),
    };
    let Some(mut session) = open(
        case,
        name,
        linked(1),
        vec![answer(case.mint), answer(case.mint)],
    )
    .await?
    else {
        return Ok(unavailable());
    };
    let first = start(case, &mut session, &case.mint.next("paid-before-outage")).await?;
    completed(&finished(subject, &session.route, &first).await?)?;
    let before = activity(subject, &session.name).await?;
    if before.provider_requests.len() != 1 {
        return Err("the fixture did not establish a stored account before the outage".into());
    }
    if !arrange(subject, &session.name, state).await? {
        return Ok(unavailable());
    }
    session.route = owner_route(case, &session.name).await?;
    let id = case.mint.next("parent-wait-send");
    let prompt = case.mint.next("parent-wait-prompt");
    let reply: SendReply = decode(
        ops::SESSION_SEND,
        expect_ok(
            ops::SESSION_SEND,
            call(
                &session.route,
                ops::SESSION_SEND,
                case.params(&session, &prompt, &id, None),
            )
            .await?,
        )?,
    )?;
    let session_name = &session.name;
    let advance = |ms| async move {
        subject
            .advance_retention_clock(session_name, ms)
            .await
            .map_err(|e| e.to_string())
    };
    for _ in 0..MAX_POLLS {
        let current = activity(subject, &session.name).await?;
        no_paid_work(&before, &current)?;
        if current.parent_wait_checks > before.parent_wait_checks {
            break;
        }
        subject.pause().await;
    }
    if activity(subject, &session.name).await?.parent_wait_checks == before.parent_wait_checks {
        return Err("the runner did not encounter the unavailable parent".into());
    }
    advance(if ending.is_some() { 59_999 } else { 1_000 }).await?;
    no_paid_work(&before, &activity(subject, &session.name).await?)?;
    let last = crate::drive::head(&session.route).await?.last_run_state;
    if last.is_some_and(|last| last.run_id != first && RunState::parse(&last.state).is_terminal()) {
        return Err("the parent wait ended before 60 seconds".into());
    }
    if case.declared.contains(&Capability::SendStatus)
        && send_status(&session.route, &id).await?.send_state() == SendState::NotDelivered
    {
        return Err("the waiting send was declared undelivered before 60 seconds".into());
    }
    if ending.is_some() {
        advance(1).await?;
    } else {
        if !arrange(subject, &session.name, linked(2)).await? {
            return Ok(unavailable());
        }
        session.route = owner_route(case, &session.name).await?;
        advance(1).await?;
    }
    let run = wait_send_run_after(
        subject,
        &session.route,
        case.declared,
        &id,
        &reply,
        Some(&first),
    )
    .await?;
    let result = finished(subject, &session.route, &run).await?;
    let after = activity(subject, &session.name).await?;
    if let Some((class, code)) = ending {
        failure(&result, class, code)?;
        no_paid_work(&before, &after)?;
        if code == SCOPE_PARENT_PENDING {
            let in_chat = holding(&read_all(&session.route).await?.1, &prompt) != 0;
            check_receipt(case, &session, &id, REASON_SCOPE_PARENT_PENDING, in_chat).await?;
        }
    } else {
        completed(&result)?;
        if after.provider_requests.len() != 2 || after.provider_requests[1].run_id != run {
            return Err(
                "the waiting send did not reach the provider once the parent was live".into(),
            );
        }
    }
    Ok(Ending::Passed)
}

async fn non_owner<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let Some(mut session) = open(
        case,
        name,
        linked(1),
        vec![answer(case.mint), answer(case.mint)],
    )
    .await?
    else {
        return Ok(unavailable());
    };
    let carrier = case.subject.stranger_stamp();
    let route = crate::send_helpers::open_with_carrier(case, &mut session, name, &carrier).await?;
    let before = activity(case.subject, &session.name).await?;
    let earlier_run = crate::drive::head(&session.route)
        .await?
        .last_run_state
        .map(|last| last.run_id);
    let id = case.mint.next("carrier-send");
    let mut params = case.params(&session, &case.mint.next("carrier-prompt"), &id, None);
    if !case.declared.contains(&Capability::DeliveryOrder) {
        params.as_object_mut().unwrap().remove("send_id");
    }
    let reply: SendReply = decode(
        ops::SESSION_SEND,
        expect_ok(
            ops::SESSION_SEND,
            call(&route, ops::SESSION_SEND, params).await?,
        )?,
    )?;
    let end = wait_run_end(
        case.subject,
        &session.route,
        case.declared,
        earlier_run.as_deref(),
        &reply,
    )
    .await?;
    completed(&run_result(&session.route, &end.run_id).await?)?;
    let after = activity(case.subject, &session.name).await?;
    let paid = &after.questions[before.questions.len()..];
    if paid.is_empty()
        || paid.iter().any(|q| {
            q.agent_id.as_deref() != Some(AGENT) || q.project_id.as_deref() != Some(PROJECT)
        })
    {
        return Err(
            "the non-owner's send did not ask the budget owner with the session's payer".into(),
        );
    }
    Ok(Ending::Passed)
}

async fn stranger_refusal<R: RunnerRoute>(
    route: &R,
    who: &str,
    method: &str,
    params: Value,
    code: &str,
) -> Check {
    let what = format!("{who}'s unscoped {method}");
    expect_code(
        &what,
        &expect_error(&what, request(route, method, params).await?)?,
        code,
    )
}

async fn unscoped_after_parent_ended<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let subject = case.subject;
    let Some(mut session) = open(
        case,
        name,
        linked(1),
        vec![answer(case.mint), answer(case.mint)],
    )
    .await?
    else {
        return Ok(unavailable());
    };
    let mut skipped = Vec::new();
    let (run, send_id, fork) = if case.declared.contains(&Capability::ForkAnswer) {
        session = crate::fork_answer::start(case, session, None).await?;
        let run = head(&session.route)
            .await?
            .last_run_state
            .ok_or("paid fork base has no run")?
            .run_id;
        let send_id = session
            .first
            .as_ref()
            .ok_or("paid fork base has no send")?
            .0
            .clone();
        let fork = crate::fork_answer::prepare(&session.route).await?;
        (run, send_id, Some(fork))
    } else {
        skipped.push("session.fork_ask: fork_answer not declared");
        let send_id = case.mint.next("paid-send");
        (start(case, &mut session, &send_id).await?, send_id, None)
    };
    let result = finished(subject, &session.route, &run).await?;
    completed(&result)?;
    let receipt = if case.declared.contains(&Capability::SendStatus) {
        let receipt = send_status(&session.route, &send_id).await?;
        if matches!(
            receipt.send_state(),
            SendState::Pending | SendState::NotDelivered
        ) {
            return Err(format!("the paid send has no settled receipt: {receipt:?}"));
        }
        Some(receipt)
    } else {
        skipped.push("session.send_status: send_status not declared");
        None
    };
    let mut before = activity(subject, &session.name).await?;
    for _ in 0..MAX_POLLS {
        if before.usage_reports.iter().any(|r| r.run_id == run) {
            break;
        }
        subject.pause().await;
        before = activity(subject, &session.name).await?;
    }
    if !before.provider_requests.iter().any(|r| {
        r.run_id == run
            && r.agent_id.as_deref() == Some(AGENT)
            && r.project_id.as_deref() == Some(PROJECT)
            && before
                .questions
                .iter()
                .any(|q| q.request_id == r.budget_request_id && q.granted_hold_id.is_some())
            && before.usage_reports.contains(r)
    }) {
        return Err(
            "the completed run was not observed at the provider and billed to its parent".into(),
        );
    }
    // Prepare a valid send while the ordinary route can still expose its
    // retention policy. The unscoped refusal must not depend on bad input.
    let send_params = prepare_send(&session.route, new_send(case, &session.name)).await?;
    if !arrange(subject, &session.name, BillingScope::ParentEnded).await? {
        return Ok(Ending::Inapplicable(
            "adapter cannot end the billing scope's parent link".into(),
        ));
    }
    let Some([owner, stranger, parent]) = subject
        .billing_unscoped_routes(case.handle.inner(), &session.name)
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(Ending::Inapplicable(
            "adapter cannot open session-bound routes without a scope (billing_unscoped_routes)"
                .into(),
        ));
    };

    if run_result(&owner, &run).await? != result {
        return Err("the owner's unscoped run.result changed the stored result".into());
    }
    if let Some(receipt) = receipt {
        if send_status(&owner, &send_id).await? != receipt {
            return Err(
                "the owner's unscoped session.send_status changed the stored receipt".into(),
            );
        }
    }
    for (who, route) in [("another module", &stranger), ("the parent owner", &parent)] {
        stranger_refusal(
            route,
            who,
            ops::RUN_RESULT,
            json!({"run_id":run}),
            errors::SCOPE_OWNER_MISMATCH,
        )
        .await?;
        if case.declared.contains(&Capability::SendStatus) {
            stranger_refusal(
                route,
                who,
                ops::SESSION_SEND_STATUS,
                json!({"send_id":send_id}),
                errors::UNKNOWN_SEND,
            )
            .await?;
        }
        if case.declared.contains(&Capability::SessionRetention) {
            stranger_refusal(
                route,
                who,
                ops::SESSION_RELEASE,
                json!({}),
                errors::SCOPE_OWNER_MISMATCH,
            )
            .await?;
        }
    }
    for (method, params) in [
        (ops::SESSION_SEND, send_params),
        (ops::SESSION_READ, json!({"from_ordinal":0})),
        (ops::SESSION_HEAD, json!({})),
    ] {
        stranger_refusal(
            &owner,
            "the owner",
            method,
            params,
            errors::SCOPE_OWNER_MISMATCH,
        )
        .await?;
    }
    if let Some(fork) = fork {
        stranger_refusal(
            &owner,
            "the owner",
            ops::SESSION_FORK_ASK,
            json!({
                "fork_id": fork,
                "ask_id": case.mint.next("ask"),
                "question": "May this fork spend?"
            }),
            errors::UNKNOWN_FORK,
        )
        .await?;
    }
    let after_probes = activity(subject, &session.name).await?;
    no_paid_work(&before, &after_probes)?;
    if before.releases != after_probes.releases
        || before.usage_reports != after_probes.usage_reports
    {
        return Err("an unscoped read or refusal reached the budget owner".into());
    }
    if case.declared.contains(&Capability::SessionRetention) {
        let release = expect_ok(
            "the owner's unscoped session.release",
            call(&owner, ops::SESSION_RELEASE, json!({})).await?,
        )?;
        if release != json!({"state":"pending"}) && release != json!({"state":"deleted"}) {
            return Err(format!(
                "the owner's unscoped release did not close the session: {release}"
            ));
        }
        if release["state"] == "deleted" {
            let again = expect_ok(
                "the owner's repeated unscoped session.release",
                call(&owner, ops::SESSION_RELEASE, json!({})).await?,
            )?;
            if again != json!({"state":"absent"}) {
                return Err(format!(
                    "the deleted session was not absent on release retry: {again}"
                ));
            }
        }
    } else {
        skipped.push("session.release: session_retention not declared");
    }
    no_paid_work(&before, &activity(subject, &session.name).await?)?;
    Ok(if skipped.is_empty() {
        Ending::Passed
    } else {
        Ending::PassedWithInapplicableRule(skipped.join("; "))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn billing_owner_tolerates_only_unspent_rechecks_of_the_paused_question() {
        let mut pending = BillingBudgetQuestion::new("step-two");
        pending.run_id = Some("run".into());
        let before = BillingOwnerActivity {
            questions: vec![pending.clone()],
            ..BillingOwnerActivity::default()
        };
        let mut after = before.clone();
        after.questions.push(pending.clone());
        assert_eq!(
            spending_rechecks_released(&before, &after, &pending),
            Ok(true)
        );
        assert!(no_paid_work(&before, &after).is_err());

        after.questions[1].granted_hold_id = Some("unused-hold".into());
        assert_eq!(
            spending_rechecks_released(&before, &after, &pending),
            Ok(false)
        );
        after
            .releases
            .push(BillingHoldRelease::new("unused-hold", None));
        assert_eq!(
            spending_rechecks_released(&before, &after, &pending),
            Ok(true)
        );
        assert!(no_paid_work(&before, &after).is_err());

        after.questions[1].request_id = "new-step".into();
        assert!(spending_rechecks_released(&before, &after, &pending).is_err());
        after.questions[1]
            .request_id
            .clone_from(&pending.request_id);
        after.questions[1].run_id = Some("another-run".into());
        assert!(spending_rechecks_released(&before, &after, &pending).is_err());
        after.questions[1].run_id.clone_from(&pending.run_id);
        after.questions[1].credential_id = Some("another-key".into());
        assert!(spending_rechecks_released(&before, &after, &pending).is_err());
    }
}
