use std::{
    collections::BTreeSet,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use cortexkit_role_harness::{CrashDriver, HarnessError, KillPoint};
use cortexkit_role_llm_runner::{
    capabilities, ops, read::HeadModel, run::states, send::SendReply,
    session_change::RefreshRequest,
};
use serde_json::{json, Value};
use tokio::{sync::watch, time::timeout};

use crate::{
    cases::{Case, Ending, Session},
    drive::{
        call, decode, expect_ok, head, require_send_run, run_result, wait_send_run_after, Mint,
        MAX_POLLS,
    },
    on_spend_limit::limit_value,
    Capability, LlmRunnerSubject, RecordingRoutingPeer, RunnerRoute, Script, ScriptedPart,
    ScriptedToolCall, ScriptedTurn,
};

/// Optional `Harness::kill_at` point: stop just after publishing the paused
/// run's terminal event, before sending its withdrawal. On restart use the
/// same state root and budget peer. The cut may close the cancel's reply route.
pub const CARD_WITHDRAWAL_CUT: &str = "CardWithdrawalAfterTerminal";

pub(crate) const BUDGET: &str = "card_withdrawal_budget";
pub(crate) const ROUTING: &str = "card_withdrawal_routing";
pub(crate) const RETRY: &str = "card_withdrawal_retry";
pub(crate) const RESTART: &str = "card_withdrawal_restart";
pub(crate) const LATE_YES: &str = "card_withdrawal_late_yes";
pub(crate) const NEXT_RUN: &str = "card_withdrawal_next_run";
pub(crate) const INTERRUPT: &str = "card_withdrawal_interrupt";

const VERDICT: &str = "budget.verdict";
const WITHDRAW: &str = "budget.withdraw";
const RELEASE: &str = "budget.release";
const LATE_HOLD: &str = "late-approval-hold";
const NEXT_HOLD: &str = "next-run-hold";
const ROUTE_ADMIT: &str = "route.account_for";
const ROUTE_RELEASE: &str = "route.account_release";
const MANAGEMENT_TIMEOUT: Duration = Duration::from_secs(60);

type Check<T = ()> = Result<T, String>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReplyMode {
    HeldWithdrawal,
    UnreadableOnce,
    AlreadyAnswered,
    LateAllow,
    Immediate,
    AnswerCheck { silent: bool },
    Decline { allow_first_step: bool },
    BillingOwner,
}

#[derive(Debug, Default)]
struct Journal {
    requests: Vec<(String, Value)>,
    card_request: Option<String>,
    first_verdict: Option<String>,
    withdrawals: usize,
    hold_repeat_verdict: bool,
    late_verdict_waiting: bool,
    allow_fresh_requests: bool,
    person_declined: bool,
    declined_at: Option<usize>,
}

/// Scripted budget owner for the `card_withdrawal` cases. Forward the actual
/// request method and params to [`Self::request`]. Clones share a journal that
/// is independent of the runner's storage and survives a crash cut.
#[derive(Clone, Debug)]
pub struct CardWithdrawalBudgetPeer {
    mode: ReplyMode,
    limit: Value,
    journal: Arc<Mutex<Journal>>,
    release_answer: Arc<watch::Sender<bool>>,
}

/// The owner allows the call and holds its price for a day.
fn allowed(hold: &str) -> Value {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock after 1970")
        .as_millis() as u64;
    json!({"decision":"allow", "hold_id":hold, "hold_expires_at_ms":now + 86_400_000})
}

impl CardWithdrawalBudgetPeer {
    fn new(mode: ReplyMode, limit: Value) -> Self {
        Self {
            mode,
            limit,
            journal: Arc::default(),
            release_answer: Arc::new(watch::channel(false).0),
        }
    }

    pub(crate) fn answer_check(limit: Value, silent: bool) -> Self {
        Self::new(ReplyMode::AnswerCheck { silent }, limit)
    }

    pub(crate) fn declining(limit: Value, allow_first_step: bool) -> Self {
        Self::new(ReplyMode::Decline { allow_first_step }, limit)
    }

    pub(crate) fn billing_owner(limit: Value) -> Self {
        Self::new(ReplyMode::BillingOwner, limit)
    }

    pub(crate) fn decline(&self) -> Check<String> {
        let mut journal = self.journal.lock().unwrap();
        let id = journal
            .card_request
            .clone()
            .ok_or("budget owner filed no card")?;
        journal.person_declined = true;
        Ok(id)
    }

    pub(crate) fn declined_at(&self) -> Option<usize> {
        self.journal.lock().unwrap().declined_at
    }

    /// Record the request and return the raw JSON RESPONSE body, including
    /// its `result` envelope. Forward the body unchanged, even if a scripted
    /// reply is unreadable as a budget answer. Poll requests independently:
    /// a held response must not block other requests arriving at the owner.
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, HarnessError> {
        let mut held = false;
        let answer = {
            let mut journal = self.journal.lock().unwrap();
            journal.requests.push((method.into(), params.clone()));
            match method {
                VERDICT => {
                    let id = params["request_id"]
                        .as_str()
                        .filter(|id| !id.is_empty())
                        .ok_or_else(|| HarnessError::new("budget.verdict has no request_id"))?;
                    if let ReplyMode::Decline { allow_first_step } = self.mode {
                        if journal.person_declined && journal.card_request.as_deref() == Some(id) {
                            let index = journal.requests.len() - 1;
                            journal.declined_at.get_or_insert(index);
                            let mut limit = self.limit.clone();
                            limit["reason"] = json!("declined");
                            json!({"decision":"refuse", "limit":limit})
                        } else if params["kind"] != "model"
                            || journal.declined_at.is_some()
                            || allow_first_step
                                && journal.first_verdict.get_or_insert_with(|| id.into()) == id
                        {
                            allowed(&format!("hold-{id}"))
                        } else if params["card"] == "never" {
                            json!({"decision":"refuse", "limit":self.limit})
                        } else {
                            journal.card_request.get_or_insert_with(|| id.into());
                            json!({"decision":"pending", "limit":self.limit, "card_id":"open-card"})
                        }
                    } else if self.mode == ReplyMode::BillingOwner {
                        if params["kind"] != "model"
                            || journal.first_verdict.get_or_insert_with(|| id.into()) == id
                            || *self.release_answer.borrow()
                        {
                            let new_hold = format!("hold-{id}");
                            allowed(params["hold_id"].as_str().unwrap_or(&new_hold))
                        } else if params["card"] == "never" {
                            json!({"decision":"refuse", "limit":self.limit})
                        } else {
                            journal.card_request.get_or_insert_with(|| id.into());
                            json!({"decision":"pending", "limit":self.limit,"card_id":"open-card"})
                        }
                    } else if let ReplyMode::AnswerCheck { silent } = self.mode {
                        if journal.first_verdict.get_or_insert_with(|| id.into()) == id {
                            allowed(NEXT_HOLD)
                        } else {
                            held = silent;
                            if params["card"] == "never" {
                                json!({"decision":"refuse", "limit":self.limit})
                            } else {
                                journal.card_request.get_or_insert_with(|| id.into());
                                json!({"decision":"pending", "limit":self.limit,"card_id":"open-card"})
                            }
                        }
                    } else if journal.card_request.as_deref() != Some(id)
                        && journal.allow_fresh_requests
                    {
                        allowed(NEXT_HOLD)
                    } else if params["card"] == "never" {
                        json!({"decision":"refuse", "limit":self.limit})
                    } else if journal.card_request.as_deref() == Some(id)
                        && journal.hold_repeat_verdict
                    {
                        journal.late_verdict_waiting = true;
                        held = true;
                        allowed(LATE_HOLD)
                    } else {
                        journal.card_request.get_or_insert_with(|| id.into());
                        json!({"decision":"pending", "limit":self.limit, "card_id":"open-card"})
                    }
                }
                WITHDRAW => {
                    journal.withdrawals += 1;
                    held = self.mode == ReplyMode::HeldWithdrawal;
                    match self.mode {
                        ReplyMode::UnreadableOnce if journal.withdrawals == 1 => {
                            json!({"withdrawn":"unreadable"})
                        }
                        ReplyMode::AlreadyAnswered | ReplyMode::LateAllow => {
                            json!({"withdrawn":false})
                        }
                        _ => json!({"withdrawn":true}),
                    }
                }
                RELEASE => json!({"released":true}),
                _ => {
                    return Err(HarnessError::new(format!(
                        "unsupported budget method {method}"
                    )))
                }
            }
        };
        if held {
            let _ = self
                .release_answer
                .subscribe()
                .wait_for(|ready| *ready)
                .await;
        }
        Ok(json!({"result":answer}))
    }

    pub(crate) fn release(&self) {
        self.release_answer.send_replace(true);
    }

    pub(crate) fn requests(&self) -> Vec<(String, Value)> {
        self.journal.lock().unwrap().requests.clone()
    }

    fn card_request(&self) -> Check<String> {
        let journal = self.journal.lock().unwrap();
        let id = journal
            .card_request
            .clone()
            .ok_or("budget owner filed no card")?;
        let question = journal.requests.iter().find(|(method, body)| {
            method == VERDICT && body["request_id"] == id && body["card"] != "never"
        });
        if !matches!(question, Some((_, body)) if body.get("hold_id").is_none()) {
            return Err(
                "the first spending card did not come from a question without a hold".into(),
            );
        }
        Ok(id)
    }
}

fn unavailable(what: &str) -> Ending {
    Ending::Inapplicable(format!("adapter does not support {what}"))
}

fn script(mint: &Mint, tool: Option<&ScriptedToolCall>) -> Script {
    let first = tool.map_or_else(
        || mint.text("withdrawal-answer").0,
        |tool| ScriptedPart::ToolCall(tool.clone()),
    );
    Script {
        turns: vec![
            ScriptedTurn::new(vec![first]),
            ScriptedTurn::new(vec![mint.text("after-withdrawal").0]),
        ],
    }
}

async fn send<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &mut Session<S::Route>,
    delivery: &str,
) -> Check<(String, SendReply)> {
    let id = case.mint.next("send");
    let prompt = case.mint.next("prompt");
    let params = case.params(session, &prompt, &id, Some(delivery));
    let answer = timeout(
        MANAGEMENT_TIMEOUT,
        call(&session.route, ops::SESSION_SEND, params),
    )
    .await
    .map_err(|_| "session.send did not answer while withdrawal was unresolved")??;
    let reply = decode("session.send", expect_ok("session.send", answer)?)?;
    session.first.get_or_insert((id.clone(), prompt));
    Ok((id, reply))
}

async fn pause_run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &mut Session<S::Route>,
) -> Check<String> {
    let (id, reply) = send(case, session, "queue").await?;
    let run = require_send_run(case.subject, &session.route, case.declared, &id, &reply).await?;
    for _ in 0..MAX_POLLS {
        let result = run_result(&session.route, &run).await?;
        if result.state == states::PAUSED && result.reason.as_deref() == Some("spend_limit") {
            return Ok(run);
        }
        if result.run_state().is_terminal() {
            return Err(format!(
                "run ended {} instead of pausing for spend_limit",
                result.state
            ));
        }
        case.subject.pause().await;
    }
    Err("run did not pause for spend_limit".into())
}

async fn cancel<R: RunnerRoute>(route: &R, run: &str) -> Check {
    let answer = timeout(
        MANAGEMENT_TIMEOUT,
        call(route, ops::RUN_CANCEL, json!({"run_id":run})),
    )
    .await
    .map_err(|_| "run.cancel did not answer while withdrawal was unresolved")??;
    let ack = expect_ok("run.cancel", answer)?;
    if ack != "ack" {
        return Err(format!(
            "cancel of a spend-limit pause answered {ack}, not ack"
        ));
    }
    Ok(())
}

async fn terminal<S: LlmRunnerSubject<Route: RunnerRoute>>(
    subject: &S,
    route: &S::Route,
    run: &str,
    expected: &str,
) -> Check {
    for _ in 0..MAX_POLLS {
        let result = run_result(route, run).await?;
        if result.run_state().is_terminal() {
            return if result.state == expected {
                Ok(())
            } else {
                Err(format!("run ended {}, expected {expected}", result.state))
            };
        }
        subject.pause().await;
    }
    Err(format!(
        "run did not end {expected} while observing card cleanup"
    ))
}

fn withdrawal_count(peer: &CardWithdrawalBudgetPeer, card: &str) -> Check<usize> {
    let requests = peer.requests();
    let mut count = 0;
    for (_, body) in requests.iter().filter(|(method, _)| method == WITHDRAW) {
        if body["request_id"] != card {
            return Err(format!(
                "budget.withdraw named {}, expected card request_id {card}",
                body["request_id"]
            ));
        }
        count += 1;
    }
    Ok(count)
}

async fn observed<S: LlmRunnerSubject>(
    subject: &S,
    what: &str,
    mut seen: impl FnMut() -> Check<bool> + Send,
) -> Check {
    for _ in 0..MAX_POLLS {
        if seen()? {
            return Ok(());
        }
        subject.pause().await;
    }
    Err(format!("did not observe {what} within {MAX_POLLS} polls"))
}

async fn install<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    peer: &CardWithdrawalBudgetPeer,
) -> Check<bool> {
    case.subject
        .install_card_withdrawal_budget_peer(&session.name, peer.clone())
        .await
        .map_err(|e| e.message)
}

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let describe = case.checked_describe().await?;
    if !describe.declares(capabilities::CARD_WITHDRAWAL) {
        return Ok(Ending::Inapplicable(
            "card_withdrawal is not declared on the wire".into(),
        ));
    }
    if name == ROUTING {
        if !case.subject.routing_peer_error_replies() {
            return Ok(unavailable("scripted routing ERROR replies"));
        }
        // A runner can ask routing for its accounts without offering callers a sign-in
        // method, so the adapter's peer decides, not `routed_accounts`.
        let method = describe
            .routed_accounts
            .as_ref()
            .and_then(|methods| methods.first())
            .map_or("api_key", String::as_str);
        return routing(case, method).await;
    }
    if name == LATE_YES {
        for mode in [ReplyMode::AlreadyAnswered, ReplyMode::LateAllow] {
            if let Ending::Inapplicable(why) = late_answer(case, mode).await? {
                return Ok(Ending::Inapplicable(why));
            }
        }
        return Ok(Ending::Passed);
    }
    let mode = match name {
        RETRY => ReplyMode::UnreadableOnce,
        BUDGET | NEXT_RUN | INTERRUPT => ReplyMode::HeldWithdrawal,
        _ => return Err(format!("unknown card-withdrawal case {name}")),
    };
    let mut session = case.open(name, script(case.mint, None)).await?;
    let peer = CardWithdrawalBudgetPeer::new(mode, limit_value(case.mint.next("limit")));
    if !install(case, &session, &peer).await? {
        return Ok(unavailable("a scripted withdrawal budget owner"));
    }
    let result = budget(case, &mut session, &peer, name).await;
    // Let a blocked request finish even when the runner fails the case.
    peer.release();
    result
}

async fn budget<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &mut Session<S::Route>,
    peer: &CardWithdrawalBudgetPeer,
    name: &str,
) -> Check<Ending> {
    let run = pause_run(case, session).await?;
    let card = peer.card_request()?;
    if withdrawal_count(peer, &card)? != 0 {
        return Err("the budget owner received a withdrawal while the run was still paused".into());
    }
    if name == INTERRUPT {
        peer.journal.lock().unwrap().allow_fresh_requests = true;
        send(case, session, "interrupt").await?;
    } else {
        cancel(&session.route, &run).await?;
    }
    terminal(case.subject, &session.route, &run, states::CANCELLED).await?;
    if name == NEXT_RUN {
        return next_run(case, session, peer, &run, &card).await;
    }

    let attempts = if name == RETRY { 2 } else { 1 };
    observed(case.subject, "budget.withdraw for the open card", || {
        Ok(withdrawal_count(peer, &card)? >= attempts)
    })
    .await?;
    if name == RETRY {
        for _ in 0..MAX_POLLS {
            if withdrawal_count(peer, &card)? != attempts {
                return Err("budget.withdraw kept retrying after a readable answer".into());
            }
            case.subject.pause().await;
        }
    }
    Ok(Ending::Passed)
}

async fn routing<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    method: &str,
) -> Check<Ending> {
    let fixture = case
        .subject
        .routed_account_fixture(method)
        .await
        .map_err(|e| e.message)?;
    let peer = RecordingRoutingPeer::new(method, fixture).map_err(|e| e.message)?;
    peer.set_withdrawal_card_limit(limit_value(case.mint.next("routing-limit")));
    let mut session = case.open(ROUTING, script(case.mint, None)).await?;
    case.subject
        .install_routing_peer(&session.name, peer.clone())
        .await
        .map_err(|e| e.message)?;
    let run = pause_run(case, &mut session).await?;
    let calls = peer.calls();
    let question = calls
        .iter()
        .find(|call| call.method == ROUTE_ADMIT && call.body["card"] != "never")
        .ok_or("routing received no admission that could have opened the card")?;
    let admission = question.body["admission_id"]
        .as_str()
        .ok_or("routing question has no admission_id")?;
    cancel(&session.route, &run).await?;
    terminal(case.subject, &session.route, &run, states::CANCELLED).await?;
    observed(
        case.subject,
        "route.account_release for the paused admission",
        || {
            let calls = peer.calls();
            let mut released = false;
            for call in calls.iter().filter(|call| call.method == ROUTE_RELEASE) {
                if call.body["admission_id"] != admission || call.runner != question.runner {
                    return Err(format!(
                        "routing released the wrong admission: {:?}",
                        call.body
                    ));
                }
                released = true;
            }
            Ok(released)
        },
    )
    .await?;
    Ok(Ending::Passed)
}

async fn late_answer<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    mode: ReplyMode,
) -> Check<Ending> {
    let tool = case.mint.call("unexpected-approval-tool");
    let label = if mode == ReplyMode::LateAllow {
        "card_withdrawal_late_yes_in_flight"
    } else {
        LATE_YES
    };
    let mut session = case.open(label, script(case.mint, Some(&tool))).await?;
    let peer = CardWithdrawalBudgetPeer::new(mode, limit_value(case.mint.next("limit")));
    if !install(case, &session, &peer).await? {
        return Ok(unavailable("a scripted withdrawal budget owner"));
    }
    let result = check_late_answer(case, &mut session, &tool, &peer).await;
    peer.release();
    result.map(|()| Ending::Passed)
}

async fn check_late_answer<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &mut Session<S::Route>,
    tool: &ScriptedToolCall,
    peer: &CardWithdrawalBudgetPeer,
) -> Check {
    let run = pause_run(case, session).await?;
    let card = peer.card_request()?;
    if peer.mode == ReplyMode::LateAllow {
        peer.journal.lock().unwrap().hold_repeat_verdict = true;
        observed(
            case.subject,
            "a verdict in flight before cancellation",
            || Ok(peer.journal.lock().unwrap().late_verdict_waiting),
        )
        .await?;
    }
    cancel(&session.route, &run).await?;
    terminal(case.subject, &session.route, &run, states::CANCELLED).await?;
    if peer.mode == ReplyMode::LateAllow {
        // The hold did not exist when cancel ended the run: only now can the
        // outstanding verdict return it. It must still be given back.
        let before = peer.requests().len();
        peer.release();
        observed(
            case.subject,
            "budget.release for the late allow's hold",
            || {
                Ok(peer.requests()[before..]
                    .iter()
                    .any(|(method, body)| method == RELEASE && body["hold_id"] == LATE_HOLD))
            },
        )
        .await?;
    } else {
        observed(
            case.subject,
            "budget.withdraw answered withdrawn: false",
            || Ok(withdrawal_count(peer, &card)? >= 1),
        )
        .await?;
    }
    for _ in 0..MAX_POLLS {
        if peer.mode == ReplyMode::AlreadyAnswered {
            let requests = peer.requests();
            if requests
                .iter()
                .skip_while(|(method, _)| method != WITHDRAW)
                .any(|(method, _)| method == VERDICT)
            {
                return Err(
                    "a readable withdrawn: false led to a new verdict for the ended run".into(),
                );
            }
            if withdrawal_count(peer, &card)? != 1 {
                return Err("a readable withdrawn: false did not stop withdrawal retries".into());
            }
        }
        if case
            .subject
            .model_invocations(&session.name)
            .await
            .map_err(|e| e.message)?
            != 0
            || case.subject.tool_invocations(&tool.arguments).await != 0
        {
            return Err("a late approval started a model step or tool for the ended run".into());
        }
        case.subject.pause().await;
    }
    Ok(())
}

/// Change the session's model with `session.refresh` and `plan.model`.
async fn refresh_to_second_model<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
) -> Check<Option<HeadModel>> {
    let Some([model, _]) = case
        .subject
        .head_selection_models(&session.name)
        .await
        .map_err(|e| e.message)?
    else {
        return Ok(None);
    };
    // Only the parameters of the session's first send carry the adapter's plan.
    let first = session.first.as_ref().map_or("", |(send_id, _)| send_id);
    let params = case.params(session, "unused", first, None);
    let mut plan = params["plan"].as_object().cloned().unwrap_or_default();
    plan.insert("model".into(), json!(model));
    let request = RefreshRequest::new(plan, "immediately", 1);
    let reply = call(&session.route, ops::SESSION_REFRESH, json!(request)).await?;
    expect_ok("refresh to the second model", reply)?;
    Ok(Some(HeadModel::new(model.provider, model.model)))
}

async fn next_run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &mut Session<S::Route>,
    peer: &CardWithdrawalBudgetPeer,
    ended: &str,
    card: &str,
) -> Check<Ending> {
    let old_model = head(&session.route).await?.model;
    let next_model = match case
        .subject
        .switch_head_model(&session.name)
        .await
        .map_err(|e| e.message)?
    {
        Some(model) => model,
        // A runner whose host can't switch the model takes it from the owner's plan.
        None => match refresh_to_second_model(case, session).await? {
            Some(model) => model,
            None => return Ok(unavailable("a second model selectable by the owner")),
        },
    };
    let old_model = old_model.ok_or("the paused session has no model")?;
    if next_model.provider == old_model.provider && next_model.model == old_model.model {
        return Err("the second model fixture stayed on the paused run's model".into());
    }
    let from = {
        let mut journal = peer.journal.lock().unwrap();
        journal.allow_fresh_requests = true;
        journal.requests.len()
    };
    // Keep the withdrawal answer held while the owner starts paid work on the
    // second model. Neither its send reply nor its first step can depend on it.
    let (id, reply) = send(case, session, "queue").await?;
    let next = wait_send_run_after(
        case.subject,
        &session.route,
        case.declared,
        &id,
        &reply,
        Some(ended),
    )
    .await?;
    if next == ended {
        return Err("the next send reused the ended run".into());
    }
    for _ in 0..MAX_POLLS {
        let requests = peer.requests();
        let mut fresh = false;
        for (_, body) in requests[from..]
            .iter()
            .filter(|(method, _)| method == VERDICT)
        {
            if body["request_id"] == card {
                return Err("the next run was asked for under the ended run's request_id".into());
            }
            fresh = true;
        }
        let model_calls = case
            .subject
            .model_requests(&session.name)
            .await
            .map_err(|e| e.message)?;
        if let Some(first) = model_calls.first() {
            if !first.model.as_ref().is_some_and(|model| {
                model.provider == next_model.provider && model.model == next_model.model
            }) {
                return Err("the next run did not start on the second model".into());
            }
            if fresh && withdrawal_count(peer, card)? >= 1 {
                return Ok(Ending::Passed);
            }
        }
        case.subject.pause().await;
    }
    Err(
        "did not observe a next run starting on its own spending question and the old withdrawal remaining unanswered"
            .into(),
    )
}

pub(crate) async fn restart<S: LlmRunnerSubject<Route: RunnerRoute>>(
    subject: &S,
    driver: &mut CrashDriver<'_, S>,
    work_dir: &Path,
    declared: &BTreeSet<Capability>,
    mint: &Mint,
) -> Check<Ending> {
    let point = KillPoint::new(CARD_WITHDRAWAL_CUT);
    if !driver.declared_points().iter().any(|d| d.point == point) {
        return Ok(unavailable(
            "a crash cut after the terminal event and before withdrawal",
        ));
    }
    let root = work_dir.join(RESTART);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let handle = driver.spawn(&root).await.map_err(|e| e.to_string())?;
    let case = Case {
        subject,
        handle: &handle,
        declared,
        mint,
    };
    if !case
        .checked_describe()
        .await?
        .declares(capabilities::CARD_WITHDRAWAL)
    {
        return Ok(Ending::Inapplicable(
            "card_withdrawal is not declared on the wire".into(),
        ));
    }
    let mut session = case.open(RESTART, script(mint, None)).await?;
    let peer = CardWithdrawalBudgetPeer::new(ReplyMode::Immediate, limit_value(mint.next("limit")));
    if !install(&case, &session, &peer).await? {
        return Ok(unavailable("a scripted withdrawal budget owner"));
    }
    let run = pause_run(&case, &mut session).await?;
    let card = peer.card_request()?;
    let trigger = async {
        // The kill can close the management route before the ack arrives.
        let _ = call(&session.route, ops::RUN_CANCEL, json!({"run_id":run})).await;
    };
    timeout(
        MANAGEMENT_TIMEOUT,
        driver.kill_at(handle, &point, Box::pin(trigger)),
    )
    .await
    .map_err(|_| "runner did not reach the post-terminal withdrawal cut")?
    .map_err(|e| e.to_string())?;
    if withdrawal_count(&peer, &card)? != 0 {
        return Err("a withdrawal already reached the budget owner before the crash cut".into());
    }
    drop(session.route);
    let handle = driver.restart(&root).await.map_err(|e| e.to_string())?;
    let route = subject
        .session_route(handle.inner(), &session.name, &subject.owner_stamp())
        .await
        .map_err(|e| e.message)?;
    terminal(subject, &route, &run, states::CANCELLED).await?;
    observed(
        subject,
        "withdrawal of the ended run's card after restart",
        || Ok(withdrawal_count(&peer, &card)? >= 1),
    )
    .await?;
    Ok(Ending::Passed)
}
