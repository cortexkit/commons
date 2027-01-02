//! `wait_for_account` on `session.send` and `waiting_send` on `session.head`
//! (CONTRACT §9.35): a person's message is kept while no account can take it
//! and goes out by itself once an account can.
//!
//! Every case here is `Inapplicable` when the runner does not declare
//! `wait_for_account` (or another group it needs). Cases that need an account
//! in a chosen state use [`crate::LlmRunnerSubject::prepare_account_wait`]
//! and [`crate::LlmRunnerSubject::release_account_wait`], whose defaults say
//! the adapter cannot drive those states (`Inapplicable`). Every session a
//! case opens for itself carries the case's exact name as its `case.open`
//! label, so fake-runner defects scoped to `(case, fault)` and session prefix
//! `cf-<case>-` never leak into another case.

use std::time::{SystemTime, UNIX_EPOCH};

use cortexkit_role_llm_runner::{
    awaits::{AwaitAction, AwaitParty, RunAwaits},
    delivery_order::{DeliveryOrder, Mode},
    errors::{self, ModelUnavailableDetail},
    ops,
    retract::{RetractReply, RetractRequest},
    run::{states as run_states, RunReason, RunState},
    send::{states as send_states, DeliveredAs, SendReply, REASON_START_REFUSED},
    send_status::SEND_ID_FIELD,
    session_hold::{SessionHoldReply, SessionHoldRequest},
    wait_for_account::WAIT_FOR_ACCOUNT_FIELD,
};
use serde_json::{json, Value};

use crate::{
    cases::{Case, Ending, Session},
    drive::{
        call, decode, expect_code, expect_error, expect_field, expect_ok, head, holding, read_all,
        run_result, send_status, MAX_POLLS,
    },
    subject::{
        AccountWaitCause, Capability, LlmRunnerSubject, Script, ScriptedTurn, NO_MODEL_HOLD,
    },
    Reply, RunnerRoute,
};

const PENDING_AWAIT: &str = "wait_for_account_pending_awaits";
const HEAD_WAITING: &str = "wait_for_account_head_waiting_send";
const DELIVERED_ONCE: &str = "wait_for_account_delivered_once";
const REPEAT_KEEPS: &str = "wait_for_account_repeat_keeps_first_decision";
const REPEAT_AFTER_REFUSAL: &str = "wait_for_account_repeat_after_refusal";
const ORDER: &str = "wait_for_account_order";
const ABSENT_REFUSES: &str = "wait_for_account_absent_refuses";
const FINAL: &str = "wait_for_account_final_refusals";
const INVALID: &str = "wait_for_account_invalid_refused";
const RETRACT: &str = "wait_for_account_retract";
const EXPIRES: &str = "wait_for_account_expires_at_ms";
const HOLD: &str = "wait_for_account_session_hold";
const FIRST_QUESTION: &str = "wait_for_account_first_question";
const FIRST_NONWAIT: &str = "wait_for_account_first_nonwait";
pub(crate) const FIRST_RESTART: &str = "wait_for_account_first_restart";

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    match name {
        PENDING_AWAIT => pending_awaits(case, name).await,
        HEAD_WAITING => head_waiting_send(case, name).await,
        DELIVERED_ONCE => delivered_once(case, name).await,
        REPEAT_KEEPS => repeat_keeps_first(case, name).await,
        REPEAT_AFTER_REFUSAL => repeat_after_refusal(case, name).await,
        ORDER => order_case(case, name).await,
        ABSENT_REFUSES => absent_refuses(case, name).await,
        FINAL => final_refusals(case, name).await,
        INVALID => invalid_refused(case, name).await,
        RETRACT => retract_while_waiting(case, name).await,
        EXPIRES => expires_at_ms(case, name).await,
        HOLD => session_hold_case(case, name).await,
        FIRST_QUESTION => first_question(case, name).await,
        FIRST_NONWAIT => first_nonwait(case).await,
        _ => Err(format!("unknown wait_for_account case {name}")),
    }
}

async fn recording_session<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Option<(Session<S::Route>, crate::RecordingRoutingPeer)>, String> {
    let describe = case.checked_describe().await?;
    let Some(methods) = describe.routed_accounts else {
        return Ok(None);
    };
    let Some(method) = methods.first() else {
        return Ok(None);
    };
    if !case.subject.routing_peer_error_replies() {
        return Ok(None);
    }
    let session = admitted_session(case, name).await?;
    let peer = crate::pool_reset::peer_for(case.subject, &session.name, method).await?;
    Ok(Some((session, peer)))
}

fn first_question_gap() -> Ending {
    Ending::Inapplicable("wait_for_account (§9.35): adapter cannot record first account questions and send scripted routing errors".into())
}

fn questions(peer: &crate::RecordingRoutingPeer) -> Vec<Value> {
    peer.calls()
        .into_iter()
        .filter(|call| call.method == "route.account_for")
        .map(|call| call.body)
        .collect()
}

fn check_questions(requests: &[Value], allow_promotion: bool) -> Result<(), String> {
    let rule = "wait_for_account (§9.35, one admission id is one question)";
    let first = requests
        .first()
        .ok_or_else(|| format!("{rule}: no route.account_for question was recorded"))?;
    let key = first["conversation_key"]
        .as_str()
        .filter(|k| !k.is_empty())
        .ok_or_else(|| format!("{rule}: missing conversation_key"))?;
    let mut current = first;
    let mut changed = false;
    for (index, request) in requests.iter().enumerate() {
        if request["conversation_key"].as_str() != Some(key)
            || request["admission_id"].as_str().is_none_or(str::is_empty)
        {
            return Err(format!(
                "{rule}: changed conversation_key or missing admission_id: {requests:?}"
            ));
        }
        if request["admission_id"] != current["admission_id"] {
            if !allow_promotion || changed || index != 1 {
                return Err(format!(
                    "{rule}: rotated or went back to a retired admission_id: {requests:?}"
                ));
            }
            changed = true;
            current = request;
        } else if request != current {
            return Err(format!(
                "{rule}: rewrote the routing body under an existing admission_id: {requests:?}"
            ));
        }
    }
    Ok(())
}

async fn begin_questions<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    peer: &crate::RecordingRoutingPeer,
) -> Result<(), String> {
    let id = case.mint.next("first-question-send");
    let params = params_with_wait(case, session, "keep this account question", &id, true);
    // A real reset, not the pool's display estimate, schedules a later ask.
    let reset = now_ms() + 1_000;
    peer.set_pool_reset_refusal(json!({"reset_at_ms":reset}));
    let sent = send_ok(
        session,
        params,
        "wait_for_account (§9.35) first definite refusal",
    )
    .await?;
    check_pending_with_awaits(
        "wait_for_account (§9.35) first definite refusal",
        &sent,
        AccountWaitCause::AccountLimit {
            next_ms: Some(reset),
        },
    )?;
    for _ in 0..MAX_POLLS {
        case.subject.pause().await;
        let asked = questions(peer);
        if asked.len() >= 2 {
            check_questions(&asked, true)?;
            return Ok(());
        }
    }
    Err("wait_for_account (§9.35): the pending send did not ask a second time".into())
}

async fn finish_questions<S: LlmRunnerSubject<Route: RunnerRoute>>(
    subject: &S,
    route: &S::Route,
    peer: &crate::RecordingRoutingPeer,
) -> Result<Ending, String> {
    let n = questions(peer).len();
    for _ in 0..MAX_POLLS {
        let count = prompt_count(route, "keep this account question").await?;
        if count > 1 {
            return Err("wait_for_account (§9.35): the waiting send ran more than once".into());
        }
        if count == 1 {
            let asked = questions(peer);
            if asked.len() <= n {
                return Err(
                    "wait_for_account (§9.35): no recorded question after routing became available"
                        .into(),
                );
            }
            check_questions(&asked, true)?;
            return Ok(Ending::PassedWithInapplicableRule("wait_for_account (§9.35): no held first routing question to distinguish a pre-store use of the first id from store-first".into()));
        }
        subject.pause().await;
    }
    Err(
        "wait_for_account (§9.35): the waiting send did not run when routing became available"
            .into(),
    )
}

async fn first_question<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let Some((session, peer)) = recording_session(case, name).await? else {
        return Ok(first_question_gap());
    };
    begin_questions(case, &session, &peer).await?;
    peer.clear_pool_reset_refusal();
    finish_questions(case.subject, &session.route, &peer).await
}

pub(crate) async fn first_restart<S: LlmRunnerSubject<Route: RunnerRoute>>(
    subject: &S,
    driver: &mut cortexkit_role_harness::CrashDriver<'_, S>,
    work_dir: &std::path::Path,
    declared: &std::collections::BTreeSet<Capability>,
    mint: &crate::drive::Mint,
) -> Result<Ending, String> {
    if !subject.supports_session_hold_restart() {
        return Ok(Ending::Inapplicable(
            "wait_for_account (§9.35): adapter cannot restart with a pending send".into(),
        ));
    }
    let root = work_dir.join(FIRST_RESTART);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let handle = driver.spawn(&root).await.map_err(|e| e.to_string())?;
    let case = Case {
        subject,
        handle: &handle,
        declared,
        mint,
    };
    let Some((session, peer)) = recording_session(&case, FIRST_RESTART).await? else {
        return Ok(first_question_gap());
    };
    begin_questions(&case, &session, &peer).await?;
    let name = session.name;
    drop(session.route);
    drop(handle);
    let handle = subject.restart(&root).await.map_err(|e| e.to_string())?;
    let route = subject
        .session_route(&handle, &name, &subject.owner_stamp())
        .await
        .map_err(|e| e.to_string())?;
    peer.clear_pool_reset_refusal();
    finish_questions(subject, &route, &peer).await
}

async fn first_nonwait<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
) -> Result<Ending, String> {
    let mut card_opened = false;
    for cause in [
        "open_card",
        errors::SPEND_CHECK_UNAVAILABLE,
        errors::SPENDING_UNSETTLED,
        "account_selection_unavailable",
        "lost_answer",
    ] {
        let Some((session, peer)) = recording_session(case, FIRST_NONWAIT).await? else {
            return Ok(first_question_gap());
        };
        let before = models(case, &session.name).await?;
        match cause {
            "open_card" => peer.set_withdrawal_card_limit(crate::on_spend_limit::limit_value(
                case.mint.next("routing-limit"),
            )),
            "lost_answer" => peer.drop_account_answers(),
            code => peer.set_account_refusal(Some(code.into())),
        }
        let params = params_with_wait(
            case,
            &session,
            "do not start a new account admission",
            &case.mint.next("nonwait-send"),
            true,
        );
        let _ = call(&session.route, ops::SESSION_SEND, params).await?;
        for _ in 0..8 {
            case.subject.pause().await;
        }
        let asked = questions(&peer);
        check_questions(&asked, false).map_err(|e| format!("{cause}: {e}"))?;
        if cause == "open_card" {
            card_opened = asked
                .first()
                .is_some_and(|request| request["card"] != "never");
        }
        if head(&session.route).await?.waiting_send.is_some() {
            return Err(format!(
                "wait_for_account (§9.35): {cause} became an account-waiting send"
            ));
        }
        // Without an answer, the run may start on the choice that routing made for
        // the run before it (§12.1), so that a person's words don't wait.
        let allowed = usize::from(cause == "lost_answer");
        if models(case, &session.name).await? > before + allowed {
            return Err(format!("wait_for_account (§9.35): {cause} bypassed the first routing answer and reached the model"));
        }
    }
    if card_opened {
        Ok(Ending::Passed)
    } else {
        Ok(Ending::PassedWithInapplicableRule(
            "wait_for_account (§9.35): the runner asked routing not to open a spending card".into(),
        ))
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX / 4))
        .unwrap_or_default()
}

fn inapplicable(what: &str) -> Ending {
    Ending::Inapplicable(format!("{what} is unavailable on this adapter"))
}

fn params_with_wait<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    prompt: &str,
    send_id: &str,
    with_member: bool,
) -> Value {
    let mut params = case.params(session, prompt, send_id, Some("queue"));
    let object = params.as_object_mut().expect("send params are an object");
    if with_member {
        object.insert(WAIT_FOR_ACCOUNT_FIELD.to_owned(), json!(true));
    } else {
        object.remove(WAIT_FOR_ACCOUNT_FIELD);
    }
    params
}

async fn admitted_session<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Session<S::Route>, String> {
    // Pure-text turns: any run that reaches the model finishes that turn in
    // one model step, whatever index the script cursor lands on.
    let turns = (0..12)
        .map(|_| ScriptedTurn::new(vec![case.mint.text("scripted-answer").0]))
        .collect();
    let mut session = case.open(name, Script { turns }).await?;
    let opening = case.mint.next("opening-prompt");
    case.run_prompt(&mut session, &opening).await?;
    Ok(session)
}

async fn models<S: LlmRunnerSubject>(case: &Case<'_, S>, session: &str) -> Result<usize, String> {
    case.subject
        .model_invocations(session)
        .await
        .map_err(|e| format!("model_invocations({session}): {e}"))
}

async fn prompt_count<R: RunnerRoute>(route: &R, prompt: &str) -> Result<usize, String> {
    let (_, messages) = read_all(route).await?;
    Ok(holding(&messages, prompt))
}

async fn arm_account_wait<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &str,
    cause: AccountWaitCause,
) -> Result<Option<String>, String> {
    case.subject
        .prepare_account_wait(session, cause)
        .await
        .map_err(|e| format!("prepare_account_wait({cause:?}): {e}"))
}

async fn arm_one_waiting<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &str,
) -> Result<Option<(AccountWaitCause, String)>, String> {
    let horizon = now_ms().saturating_add(600_000);
    let candidates = [
        AccountWaitCause::AccountLimit {
            next_ms: Some(horizon),
        },
        AccountWaitCause::AccountFree,
        AccountWaitCause::ConcurrencyFull {
            next_ms: Some(horizon),
        },
        AccountWaitCause::RoutingHold {
            next_ms: Some(horizon),
        },
        AccountWaitCause::SignInEnded,
    ];
    for cause in candidates {
        if let Some(code) = arm_account_wait(case, session, cause).await? {
            return Ok(Some((cause, code)));
        }
    }
    Ok(None)
}

async fn release<S: LlmRunnerSubject>(case: &Case<'_, S>, session: &str) -> Result<bool, String> {
    case.subject
        .release_account_wait(session)
        .await
        .map_err(|e| format!("release_account_wait: {e}"))
}

/// Check that a `send_awaits` matches the cause the adapter armed (§9.35 and
/// the RunAwaits of §6.1.1), without guessing times the runner didn't give.
fn awaits_match(cause: AccountWaitCause, wait: &RunAwaits) -> Result<(), String> {
    if !wait.well_formed() {
        return Err(format!("send_awaits is malformed: {wait:?}"));
    }
    let err = |detail: &str| Err(format!("send_awaits for {cause:?}: {detail}; got {wait:?}"));
    match cause {
        AccountWaitCause::AccountLimit { next_ms } => {
            if wait.reason != Some(RunReason::AccountLimit) {
                return err("expected reason account_limit");
            }
            if wait.next_ms.is_some() != next_ms.is_some() {
                return err("next_ms presence must match known reset time");
            }
        }
        AccountWaitCause::AccountFree => {
            if wait.reason != Some(RunReason::AccountFree) {
                return err("expected reason account_free");
            }
            if wait.next_ms.is_some() {
                return err("account_free sample/wait has no known next_ms");
            }
        }
        AccountWaitCause::ConcurrencyFull { next_ms } => {
            if wait.reason != Some(RunReason::ConcurrencyFull) {
                return err("expected reason concurrency_full");
            }
            if wait.party != AwaitParty::Runner {
                return err("concurrency_full has party runner (§6.1.1)");
            }
            if wait.next_ms.is_some() != next_ms.is_some() {
                return err("next_ms presence must match routing reset time");
            }
        }
        AccountWaitCause::RoutingHold { next_ms } => {
            if wait.reason != Some(RunReason::RoutingHold) {
                return err("expected reason routing_hold");
            }
            if wait.next_ms.is_some() != next_ms.is_some() {
                return err("next_ms presence must match known time");
            }
        }
        AccountWaitCause::SignInEnded => {
            if wait.party != AwaitParty::Person {
                return err("ended sign-in has party person");
            }
            if wait.reason != Some(RunReason::AuthRequired) {
                return err("expected reason auth_required");
            }
            if !wait
                .person
                .as_ref()
                .is_some_and(|person| person.action == AwaitAction::SignIn)
            {
                return err("person.action must be sign_in");
            }
        }
        _ => return err("not an account-wait cause"),
    }
    Ok(())
}

fn check_pending_with_awaits(
    what: &str,
    reply: &SendReply,
    cause: AccountWaitCause,
) -> Result<(), String> {
    if reply.state != send_states::PENDING {
        return Err(format!("{what}: expected state pending, got {reply:?}"));
    }
    if !reply
        .delivered
        .as_ref()
        .is_none_or(|delivered| delivered.r#as() == DeliveredAs::Pending)
    {
        return Err(format!(
            "{what}: pending reply carried a final delivery receipt: {reply:?}"
        ));
    }
    let wait = reply
        .send_awaits
        .as_ref()
        .ok_or_else(|| format!("{what}: pending reply omitted send_awaits (§9.35)"))?;
    awaits_match(cause, wait)
}

/// Read the send's current status without acting on it beyond §9.8's
/// allowed resend fallback: `session.send_status` where declared, otherwise
/// a re-send of `resend_params` (the full body the send was sent with).
async fn status_of_params<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    route: &S::Route,
    send_id: &str,
    resend_params: &Value,
) -> Result<SendReply, String> {
    if case.declared.contains(&Capability::SendStatus) {
        return send_status(route, send_id).await;
    }
    let body = expect_ok(
        "session.send resend for status (§9.8 fallback)",
        call(route, ops::SESSION_SEND, resend_params.clone()).await?,
    )?;
    decode("session.send resend", body)
}

/// Poll until `prompt` appears once and the send has been delivered. Its
/// run may still be in progress.
async fn wait_delivered_state<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    prompt: &str,
    send_id: &str,
    resend_params: &Value,
) -> Result<SendReply, String> {
    wait_for_send_state(case, session, prompt, send_id, resend_params, |state| {
        state != send_states::PENDING
    })
    .await
}

/// Poll until the prompt has been delivered once and the receipt satisfies the
/// requested state. Delivery alone is not enough for comparisons across calls.
async fn wait_for_send_state<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    prompt: &str,
    send_id: &str,
    resend_params: &Value,
    expected: impl Fn(&str) -> bool,
) -> Result<SendReply, String> {
    let mut last = String::new();
    for _ in 0..MAX_POLLS {
        let count = prompt_count(&session.route, prompt).await?;
        let status = status_of_params(case, &session.route, send_id, resend_params).await?;
        last = format!("prompt count {count}, status {status:?}");
        if count == 1 && expected(&status.state) {
            for _ in 0..3 {
                case.subject.pause().await;
            }
            let after_count = prompt_count(&session.route, prompt).await?;
            let after = status_of_params(case, &session.route, send_id, resend_params).await?;
            if after_count == 1 && expected(&after.state) {
                return Ok(after);
            }
            last = format!("after settling: prompt count {after_count}, status {after:?}");
        }
        case.subject.pause().await;
    }
    Err(format!("send {send_id} did not deliver and settle: {last}"))
}

async fn send_ok<R: RunnerRoute>(
    session: &Session<R>,
    params: Value,
    what: &str,
) -> Result<SendReply, String> {
    decode(
        what,
        expect_ok(what, call(&session.route, ops::SESSION_SEND, params).await?)?,
    )
}

// 1. Accepted as pending with send_awaits from the first answer on.
async fn pending_awaits<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let horizon = now_ms().saturating_add(600_000);
    let causes = [
        AccountWaitCause::AccountLimit {
            next_ms: Some(horizon),
        },
        AccountWaitCause::AccountFree,
        AccountWaitCause::ConcurrencyFull {
            next_ms: Some(horizon),
        },
        AccountWaitCause::RoutingHold {
            next_ms: Some(horizon),
        },
        AccountWaitCause::SignInEnded,
    ];
    let mut checked = 0usize;
    for cause in causes {
        let session = admitted_session(case, name).await?;
        let Some(_code) = arm_account_wait(case, &session.name, cause).await? else {
            continue;
        };
        let prompt = case.mint.next("wait-prompt");
        let send_id = case.mint.next("wait-send");
        let params = params_with_wait(case, &session, &prompt, &send_id, true);
        let first = send_ok(
            &session,
            params.clone(),
            "session.send with wait_for_account",
        )
        .await?;
        check_pending_with_awaits("first session.send answer", &first, cause)?;
        let status = status_of_params(case, &session.route, &send_id, &params).await?;
        check_pending_with_awaits("status of waiting send", &status, cause)?;
        let again = send_ok(&session, params, "repeat of waiting send").await?;
        check_pending_with_awaits("repeat of waiting send", &again, cause)?;
        checked += 1;
        let _ = release(case, &session.name).await?;
    }
    if checked == 0 {
        return Ok(inapplicable(
            "prepare_account_wait (no supported send-time wait cause)",
        ));
    }
    Ok(Ending::Passed)
}

// 2. waiting_send on the head for the oldest one, gone after sends run.
async fn head_waiting_send<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let session = admitted_session(case, name).await?;
    if arm_one_waiting(case, &session.name).await?.is_none() {
        return Ok(inapplicable("prepare_account_wait"));
    }
    let prompt_a = case.mint.next("first-wait-prompt");
    let id_a = case.mint.next("first-wait-send");
    let params_a = params_with_wait(case, &session, &prompt_a, &id_a, true);
    let a = send_ok(&session, params_a.clone(), "first wait_for_account send").await?;
    if a.state != send_states::PENDING {
        return Err(format!(
            "first wait_for_account send was not pending: {a:?}"
        ));
    }

    let prompt_c = case.mint.next("second-wait-prompt");
    let id_c = case.mint.next("second-wait-send");
    let params_c = params_with_wait(case, &session, &prompt_c, &id_c, true);
    let c = send_ok(&session, params_c.clone(), "second wait_for_account send").await?;
    if c.state != send_states::PENDING {
        return Err(format!(
            "second wait_for_account send was not pending: {c:?}"
        ));
    }

    let snapshot = head(&session.route).await?;
    let waiting = snapshot.waiting_send.as_ref().ok_or_else(|| {
        "session.head omitted waiting_send while wait_for_account sends are waiting (§9.35)"
            .to_owned()
    })?;
    if !waiting.well_formed() {
        return Err(format!(
            "session.head waiting_send is malformed: {waiting:?}"
        ));
    }
    if waiting.send_id != id_a {
        return Err(format!(
            "waiting_send named send {} instead of the oldest waiting send {id_a}",
            waiting.send_id
        ));
    }
    let a_status = status_of_params(case, &session.route, &id_a, &params_a).await?;
    let a_awaits = a_status
        .send_awaits
        .as_ref()
        .ok_or("waiting send omitted send_awaits in its status answer")?;
    if &waiting.awaits != a_awaits {
        return Err(format!(
            "waiting_send.awaits {:?} differs from the send's send_awaits {a_awaits:?} (§9.35)",
            waiting.awaits
        ));
    }

    let models_before = models(case, &session.name).await?;
    if !release(case, &session.name).await? {
        return Ok(inapplicable("release_account_wait"));
    }
    wait_delivered_state(case, &session, &prompt_a, &id_a, &params_a).await?;
    wait_delivered_state(case, &session, &prompt_c, &id_c, &params_c).await?;
    let after_models = models(case, &session.name).await?;
    if after_models != models_before + 2 {
        return Err(format!(
            "two waiting sends made {} model invocations, expected 2 ({models_before} -> {after_models})",
            after_models.saturating_sub(models_before)
        ));
    }
    let after_head = head(&session.route).await?;
    if let Some(still) = &after_head.waiting_send {
        return Err(format!(
            "session.head still carries waiting_send after the sends ran: {still:?}"
        ));
    }
    Ok(Ending::Passed)
}

// 3. Goes out exactly once when the account is free again, without a new send.
async fn delivered_once<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let session = admitted_session(case, name).await?;
    let Some((cause, _code)) = arm_one_waiting(case, &session.name).await? else {
        return Ok(inapplicable("prepare_account_wait"));
    };
    let before_models = models(case, &session.name).await?;
    let prompt = case.mint.next("patient-prompt");
    let send_id = case.mint.next("patient-send");
    let params = params_with_wait(case, &session, &prompt, &send_id, true);
    let first = send_ok(&session, params.clone(), "wait_for_account send").await?;
    check_pending_with_awaits("first answer", &first, cause)?;

    // While the account stays limited, the runner must hold the words by itself.
    for _ in 0..8 {
        case.subject.pause().await;
        let now_models = models(case, &session.name).await?;
        if now_models != before_models {
            return Err(format!(
                "model request went out while the account limit still holds ({before_models} -> {now_models})"
            ));
        }
        let status = status_of_params(case, &session.route, &send_id, &params).await?;
        if status.state != send_states::PENDING {
            return Err(format!(
                "waiting send stopped being pending before the account was freed: {status:?}"
            ));
        }
    }

    if !release(case, &session.name).await? {
        return Ok(inapplicable("release_account_wait"));
    }
    let settled = wait_delivered_state(case, &session, &prompt, &send_id, &params).await?;
    let after_models = models(case, &session.name).await?;
    if after_models != before_models + 1 {
        return Err(format!(
            "send after account became free used {} model invocations, expected exactly 1",
            after_models.saturating_sub(before_models)
        ));
    }
    if head(&session.route).await?.waiting_send.is_some() {
        return Err("waiting_send still present after the send ran".into());
    }
    if settled
        .delivered
        .as_ref()
        .is_some_and(|d| d.r#as() == DeliveredAs::Pending)
    {
        return Err(format!(
            "settled reply still has pending delivery receipt: {settled:?}"
        ));
    }
    // Extra resends of the same send_id never run it again.
    for member in [true, false] {
        let retry = send_ok(
            &session,
            params_with_wait(case, &session, &prompt, &send_id, member),
            "resend after delivery",
        )
        .await?;
        if retry.state == send_states::PENDING {
            return Err(format!("resend after delivery answered pending: {retry:?}"));
        }
    }
    if models(case, &session.name).await? != before_models + 1
        || prompt_count(&session.route, &prompt).await? != 1
    {
        return Err("resends after delivery started another run".into());
    }
    Ok(Ending::Passed)
}

/// Compare the durable/final parts a repeat must report identically with the
/// send's current state.
fn assert_same_send_state(
    what: &str,
    repeat: &SendReply,
    current: &SendReply,
) -> Result<(), String> {
    if repeat.state != current.state
        || repeat.run_id != current.run_id
        || repeat.send_awaits != current.send_awaits
        || repeat.delivered != current.delivered
    {
        return Err(format!(
            "{what}: repeat answered a different state from the first send: repeat {repeat:?}, current {current:?}"
        ));
    }
    Ok(())
}

// 4. A repeat with or without the member keeps the first decision.
async fn repeat_keeps_first<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    // First accepted WITH the member while the account is limited.
    let session = admitted_session(case, name).await?;
    if arm_one_waiting(case, &session.name).await?.is_none() {
        return Ok(inapplicable("prepare_account_wait"));
    }
    let before_models = models(case, &session.name).await?;
    let prompt = case.mint.next("repeat-prompt");
    let send_id = case.mint.next("repeat-send");
    let with_params = params_with_wait(case, &session, &prompt, &send_id, true);
    let without_params = params_with_wait(case, &session, &prompt, &send_id, false);

    let first = send_ok(&session, with_params.clone(), "first send with member").await?;
    if first.state != send_states::PENDING {
        return Err(format!("first send with member was not pending: {first:?}"));
    }
    // State is pinned pending while the account is limited, so comparing two
    // consecutive reads cannot race a state transition.
    let current = status_of_params(case, &session.route, &send_id, &with_params).await?;
    let repeat_without = send_ok(&session, without_params.clone(), "repeat without member").await?;
    assert_same_send_state(
        "repeat without member while pending",
        &repeat_without,
        &current,
    )?;

    let second_without = send_ok(
        &session,
        without_params.clone(),
        "second repeat without member",
    )
    .await?;
    assert_same_send_state("second repeat without member", &second_without, &current)?;

    // Once settled (final answers are durable, §9), repeats with and without
    // the member still report that send's state and never run it again.
    if !release(case, &session.name).await? {
        return Ok(inapplicable("release_account_wait"));
    }
    let settled = wait_for_send_state(case, &session, &prompt, &send_id, &with_params, |state| {
        state == send_states::FINISHED
    })
    .await?;
    let settled_status = status_of_params(case, &session.route, &send_id, &with_params).await?;
    assert_same_send_state("settled reference", &settled_status, &settled)?;
    for (member, params) in [(false, without_params.clone()), (true, with_params.clone())] {
        let retry = send_ok(&session, params, "settled repeat").await?;
        assert_same_send_state(
            if member {
                "settled repeat with member"
            } else {
                "settled repeat without member"
            },
            &retry,
            &settled_status,
        )?;
    }
    if models(case, &session.name).await? != before_models + 1
        || prompt_count(&session.route, &prompt).await? != 1
    {
        return Err("repeats of a wait_for_account send started another run".into());
    }

    // And the other direction: first accepted WITHOUT the member, repeated
    // WITH it. Repeat after the send's state has settled so comparison is exact.
    let plain_session = admitted_session(case, name).await?;
    let plain_models_before = models(case, &plain_session.name).await?;
    let plain_prompt = case.mint.next("plain-repeat-prompt");
    let plain_id = case.mint.next("plain-repeat-send");
    let plain_params = params_with_wait(case, &plain_session, &plain_prompt, &plain_id, false);
    let member_params = params_with_wait(case, &plain_session, &plain_prompt, &plain_id, true);
    send_ok(
        &plain_session,
        plain_params.clone(),
        "first send without member",
    )
    .await?;
    let plain_settled = wait_for_send_state(
        case,
        &plain_session,
        &plain_prompt,
        &plain_id,
        &plain_params,
        |state| state == send_states::FINISHED,
    )
    .await?;
    let plain_reference =
        status_of_params(case, &plain_session.route, &plain_id, &plain_params).await?;
    assert_same_send_state("plain settled reference", &plain_settled, &plain_reference)?;
    let with_repeat = send_ok(
        &plain_session,
        member_params,
        "repeat with member after absent",
    )
    .await?;
    assert_same_send_state(
        "repeat with member of a send accepted without it",
        &with_repeat,
        &plain_reference,
    )?;
    if models(case, &plain_session.name).await? != plain_models_before + 1
        || prompt_count(&plain_session.route, &plain_prompt).await? != 1
    {
        return Err(
            "repeat with member started a second run for a send first accepted without it".into(),
        );
    }
    Ok(Ending::Passed)
}

// Some runners start a run without the member and pause it instead of refusing the send.
async fn accepted_without_member<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    prompt: &str,
    send_id: &str,
    params: &Value,
    mut run_id: Option<String>,
) -> Result<Ending, String> {
    let route = &session.route;
    let mut wait_reads = 0;
    for _ in 0..MAX_POLLS {
        if run_id.is_none() {
            run_id = status_of_params(case, route, send_id, params).await?.run_id;
        }
        if let Some(id) = &run_id {
            let result = run_result(route, id).await?;
            if result.run_state().is_terminal() {
                return Err(format!(
                    "run {id} ended while the account was limited: {result:?}"
                ));
            }
            if result.awaits.is_some() {
                wait_reads += 1;
            } else if wait_reads > 0 {
                return Err(format!(
                    "run {id} lost awaits while the account was limited"
                ));
            }
        }
        if head(route)
            .await?
            .waiting_send
            .is_some_and(|waiting| waiting.send_id == send_id)
        {
            return Err(format!(
                "accepted send {send_id} appeared in session.head.waiting_send"
            ));
        }
        // Keep watching after the pause becomes visible so a run cannot end immediately after it.
        if wait_reads == 8 {
            break;
        }
        case.subject.pause().await;
    }
    let Some(run_id) = run_id else {
        return Err(format!("accepted send {send_id} did not get a run_id"));
    };
    if wait_reads < 8 {
        return Err(format!(
            "run {run_id} did not report a lasting wait with awaits while the account was limited"
        ));
    }
    if !release(case, &session.name).await? {
        return Ok(inapplicable("release_account_wait"));
    }

    for _ in 0..MAX_POLLS {
        let result = run_result(route, &run_id).await?;
        if result.run_state().is_terminal() && result.run_state() != RunState::Completed {
            return Err(format!(
                "run {run_id} did not complete after release: {result:?}"
            ));
        }
        let count = prompt_count(route, prompt).await?;
        if count > 1 {
            return Err(format!(
                "send {send_id} wrote its prompt {count} times after release"
            ));
        }
        if result.run_state() == RunState::Completed && count == 1 {
            for _ in 0..3 {
                case.subject.pause().await;
            }
            let after_count = prompt_count(route, prompt).await?;
            if after_count != 1 {
                return Err(format!(
                    "send {send_id} wrote its prompt {after_count} times after release"
                ));
            }
            return Ok(Ending::Passed);
        }
        case.subject.pause().await;
    }
    Err(format!(
        "run {run_id} did not complete with one transcript prompt after release"
    ))
}

// 5. A send refused without the member is accepted when repeated with it.
async fn repeat_after_refusal<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let session = admitted_session(case, name).await?;
    let Some((cause, code)) = arm_one_waiting(case, &session.name).await? else {
        return Ok(inapplicable("prepare_account_wait"));
    };
    let before_models = models(case, &session.name).await?;
    let prompt = case.mint.next("refused-then-wait-prompt");
    let send_id = case.mint.next("refused-then-wait-send");
    let without_params = params_with_wait(case, &session, &prompt, &send_id, false);

    let refused = match call(&session.route, ops::SESSION_SEND, without_params.clone()).await? {
        Reply::Error(error) => error,
        Reply::Response(body) => {
            let accepted: SendReply = decode(ops::SESSION_SEND, body)?;
            return accepted_without_member(
                case,
                &session,
                &prompt,
                &send_id,
                &without_params,
                accepted.run_id,
            )
            .await;
        }
    };
    expect_code("first send without member", &refused, &code)?;
    if !errors::is_wait(&refused.code) {
        return Err(format!(
            "refusal code {} is not an account/capacity wait code",
            refused.code
        ));
    }

    // A refused send is not stored: nothing in transcript, no model request,
    // no waiting_send, and unknown_send to session.send_status where declared.
    if prompt_count(&session.route, &prompt).await? != 0 {
        return Err("refused send wrote its prompt to the transcript".into());
    }
    if models(case, &session.name).await? != before_models {
        return Err("refused send started a model request".into());
    }
    if head(&session.route).await?.waiting_send.is_some() {
        return Err("refused send appeared in session.head.waiting_send".into());
    }
    if case.declared.contains(&Capability::SendStatus) {
        let status_error = expect_error(
            "session.send_status of a refused send_id",
            call(
                &session.route,
                ops::SESSION_SEND_STATUS,
                json!({"send_id": send_id}),
            )
            .await?,
        )?;
        expect_code(
            "session.send_status of a refused send_id",
            &status_error,
            errors::UNKNOWN_SEND,
        )?;
    }

    // Repeating the same send_id and body WITH the member is judged anew and
    // accepted, not treated as a reuse error or a repeat of the refusal.
    let with_params = params_with_wait(case, &session, &prompt, &send_id, true);
    let accepted = send_ok(
        &session,
        with_params.clone(),
        "repeat with member after refusal",
    )
    .await?;
    check_pending_with_awaits("repeat after refusal", &accepted, cause)?;

    if !release(case, &session.name).await? {
        return Ok(inapplicable("release_account_wait"));
    }
    wait_delivered_state(case, &session, &prompt, &send_id, &with_params).await?;
    if models(case, &session.name).await? != before_models + 1
        || prompt_count(&session.route, &prompt).await? != 1
    {
        return Err("send accepted on repeat after refusal did not go out exactly once".into());
    }
    Ok(Ending::Passed)
}

// 6. Order: a later send without the member stays behind and is judged by
// its own member when its turn comes.
async fn order_case<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let session = admitted_session(case, name).await?;
    let Some((_cause, _code)) = arm_one_waiting(case, &session.name).await? else {
        return Ok(inapplicable("prepare_account_wait"));
    };
    let before_models = models(case, &session.name).await?;

    let prompt_a = case.mint.next("order-first-prompt");
    let id_a = case.mint.next("order-first-send");
    let params_a = params_with_wait(case, &session, &prompt_a, &id_a, true);
    let first_a = send_ok(&session, params_a.clone(), "earlier send with member").await?;
    if first_a.state != send_states::PENDING {
        return Err(format!(
            "earlier wait_for_account send was not pending: {first_a:?}"
        ));
    }

    // Later send WITHOUT the member: accepted and queued behind the waiting
    // send, NOT refused for the account while it waits there.
    let prompt_b = case.mint.next("order-later-plain-prompt");
    let id_b = case.mint.next("order-later-plain-send");
    let params_b = params_with_wait(case, &session, &prompt_b, &id_b, false);
    let later_b = send_ok(
        &session,
        params_b.clone(),
        "later send without member behind a waiting send",
    )
    .await?;
    if later_b.state != send_states::PENDING {
        return Err(format!(
            "later send without member did not stay pending behind earlier send: {later_b:?}"
        ));
    }
    for _ in 0..4 {
        case.subject.pause().await;
        let b_status = status_of_params(case, &session.route, &id_b, &params_b).await?;
        if b_status.state != send_states::PENDING {
            return Err(format!(
                "later send without member overtook or left pending while earlier send still waits: {b_status:?}"
            ));
        }
        if models(case, &session.name).await? != before_models {
            return Err("a send started model work while the account limit still holds".into());
        }
    }

    // Hold A's model step once A starts so B's own turn can be placed and
    // observed deterministically after A's turn, with no wall-clock race.
    if let Err(error) = case.subject.hold_next_model_step(&session.name).await {
        if error.to_string() == NO_MODEL_HOLD {
            return Ok(Ending::Inapplicable(NO_MODEL_HOLD.into()));
        }
        return Err(format!("hold_next_model_step: {error}"));
    }
    if !release(case, &session.name).await? {
        return Ok(inapplicable("release_account_wait"));
    }

    let mut held = false;
    for _ in 0..MAX_POLLS {
        match case.subject.await_model_step(&session.name).await {
            Ok(()) => {
                held = true;
                break;
            }
            Err(error) if error.to_string() == NO_MODEL_HOLD => {
                break;
            }
            Err(_) => case.subject.pause().await,
        }
    }

    if !held {
        // No held model observation: release and check plain FIFO order once free.
        let _ = case.subject.release_model_step(&session.name).await;
        wait_delivered_state(case, &session, &prompt_a, &id_a, &params_a).await?;
        wait_delivered_state(case, &session, &prompt_b, &id_b, &params_b).await?;
        assert_prompt_order(&session.route, &prompt_a, &prompt_b).await?;
        return Ok(Ending::PassedWithInapplicableRule(
            "adapter cannot hold and observe a model step; checked FIFO order once account freed"
                .into(),
        ));
    }

    let b_while_a = status_of_params(case, &session.route, &id_b, &params_b).await?;
    if b_while_a.state != send_states::PENDING {
        let _ = case.subject.release_model_step(&session.name).await;
        return Err(format!(
            "later send without member left pending before its turn came (A still in flight): {b_while_a:?}"
        ));
    }

    let staged = case
        .subject
        .stage_start_refusal(&session.name)
        .await
        .map_err(|e| format!("stage_start_refusal: {e}"))?;
    let models_at_a_step = models(case, &session.name).await?;
    case.subject
        .release_model_step(&session.name)
        .await
        .map_err(|e| format!("release_model_step: {e}"))?;

    let Some(expected) = staged else {
        // Adapter cannot stage a refusal for B's own run: verify B still ran
        // in order behind A and never went ahead of A.
        let a_done = wait_delivered_state(case, &session, &prompt_a, &id_a, &params_a).await?;
        let b_done = wait_delivered_state(case, &session, &prompt_b, &id_b, &params_b).await?;
        assert_prompt_order(&session.route, &prompt_a, &prompt_b).await?;
        if a_done.run_id.is_some() && a_done.run_id == b_done.run_id {
            return Err(format!(
                "later queue send joined A's run ({:?}) instead of starting its own turn",
                a_done.run_id
            ));
        }
        return Ok(Ending::PassedWithInapplicableRule(
            "adapter cannot stage a pre-step run refusal; checked FIFO order of both turns".into(),
        ));
    };

    // B's turn came (A's turn ended) and B's own run was refused before its
    // first model request. Without the member B ends like any queued send
    // whose own run is refused (§9), never kept waiting with send_awaits.
    let mut b_final = None;
    for _ in 0..MAX_POLLS {
        let status = status_of_params(case, &session.route, &id_b, &params_b).await?;
        if status.state != send_states::PENDING {
            b_final = Some(status);
            break;
        }
        case.subject.pause().await;
    }
    let Some(b_reply) = b_final else {
        return Err(
            "later send without member stayed pending after its own run was refused; \
             it must end like any queued send whose run is refused (§9.35 Order)"
                .into(),
        );
    };
    if b_reply.state != send_states::NOT_DELIVERED
        || b_reply.reason.as_deref() != Some(REASON_START_REFUSED)
        || b_reply.delivered.is_some()
    {
        return Err(format!(
            "later send without member after its refused run must end not_delivered with start_refused, got {b_reply:?}"
        ));
    }
    let b_run_id = b_reply
        .run_id
        .as_deref()
        .ok_or("start_refused for later send omitted run_id (§9)")?;
    let b_run = run_result(&session.route, b_run_id).await?;
    if b_run.run_state() != RunState::Error
        || !b_run.error.as_ref().is_some_and(|error| {
            error.class == expected.class && error.provider_code == expected.provider_code
        })
    {
        return Err(format!(
            "later send's run does not carry the refusal its adapter staged ({:?} / {}): {b_run:?}",
            expected.class, expected.provider_code
        ));
    }
    if models(case, &session.name).await? != models_at_a_step {
        return Err("later send's refused run still made a model request".into());
    }
    let a_status = status_of_params(case, &session.route, &id_a, &params_a).await?;
    if a_status.run_id.as_deref() == Some(b_run_id) {
        return Err("later send reused the earlier send's run_id".into());
    }
    Ok(Ending::Passed)
}

async fn assert_prompt_order<R: RunnerRoute>(
    route: &R,
    first: &str,
    second: &str,
) -> Result<(), String> {
    let (_, messages) = read_all(route).await?;
    let ord_a: Vec<u64> = messages
        .iter()
        .filter(|m| m.message.to_string().contains(first))
        .map(|m| m.ordinal)
        .collect();
    let ord_b: Vec<u64> = messages
        .iter()
        .filter(|m| m.message.to_string().contains(second))
        .map(|m| m.ordinal)
        .collect();
    match (ord_a.as_slice(), ord_b.as_slice()) {
        ([a], [b]) if a < b => Ok(()),
        _ => Err(format!(
            "order wrong in transcript: first prompt at ordinals {ord_a:?}, second at {ord_b:?}"
        )),
    }
}

// 7. Without the member the runner keeps its ordinary behavior at the limit.
async fn absent_refuses<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let session = admitted_session(case, name).await?;
    let Some((_cause, code)) = arm_one_waiting(case, &session.name).await? else {
        return Ok(inapplicable("prepare_account_wait"));
    };
    let before_models = models(case, &session.name).await?;
    let before_len = read_all(&session.route).await?.1.len();
    let prompt = case.mint.next("plain-refused-prompt");
    let send_id = case.mint.next("plain-refused-send");
    let params = params_with_wait(case, &session, &prompt, &send_id, false);

    let what = "session.send without wait_for_account while account limit holds";
    let error = match call(&session.route, ops::SESSION_SEND, params.clone()).await? {
        Reply::Error(error) => error,
        Reply::Response(body) => {
            let accepted: SendReply = decode(ops::SESSION_SEND, body)?;
            return accepted_without_member(
                case,
                &session,
                &prompt,
                &send_id,
                &params,
                accepted.run_id,
            )
            .await;
        }
    };
    expect_code(what, &error, &code)?;
    if !errors::is_wait(&error.code) {
        return Err(format!(
            "{what}: refusal {} is not an account/concurrency wait code",
            error.code
        ));
    }
    if prompt_count(&session.route, &prompt).await? != 0
        || read_all(&session.route).await?.1.len() != before_len
    {
        return Err(format!("{what} wrote to the transcript"));
    }
    if models(case, &session.name).await? != before_models {
        return Err(format!("{what} started model work"));
    }
    if head(&session.route).await?.waiting_send.is_some() {
        return Err(format!("{what} left waiting_send on session.head"));
    }
    if case.declared.contains(&Capability::SendStatus) {
        let status_error = expect_error(
            "session.send_status after refused send",
            call(
                &session.route,
                ops::SESSION_SEND_STATUS,
                json!({"send_id": send_id}),
            )
            .await?,
        )?;
        expect_code(
            "session.send_status after refused send",
            &status_error,
            errors::UNKNOWN_SEND,
        )?;
    }
    Ok(Ending::Passed)
}

// 8. What waiting can't change is refused also with the member, and ends a
// wait that already started as not_delivered with start_refused.
async fn final_refusals<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let finals = [
        AccountWaitCause::ModelUnknown,
        AccountWaitCause::ProviderNotSignedIn,
        AccountWaitCause::RoutingFinal,
    ];
    let mut supported: Vec<(AccountWaitCause, String)> = Vec::new();
    for cause in finals {
        let session = admitted_session(case, name).await?;
        let Some(code) = arm_account_wait(case, &session.name, cause).await? else {
            continue;
        };
        let expected_code = match cause {
            AccountWaitCause::ModelUnknown => errors::MODEL_UNKNOWN,
            AccountWaitCause::ProviderNotSignedIn => errors::PROVIDER_NOT_SIGNED_IN,
            _ => errors::ACCOUNT_SELECTION_FINAL,
        };
        if code != expected_code {
            return Err(format!(
                "adapter armed {cause:?} with refusal code {code}, expected {expected_code}"
            ));
        }
        let before_models = models(case, &session.name).await?;
        let before_len = read_all(&session.route).await?.1.len();
        let prompt = case.mint.next("final-prompt");
        let send_id = case.mint.next("final-send");
        let params = params_with_wait(case, &session, &prompt, &send_id, true);
        let what = format!("session.send with wait_for_account over {cause:?}");
        let error = expect_error(
            &what,
            call(&session.route, ops::SESSION_SEND, params).await?,
        )?;
        expect_code(&what, &error, expected_code)?;
        if matches!(
            cause,
            AccountWaitCause::ModelUnknown | AccountWaitCause::ProviderNotSignedIn
        ) {
            let detail: ModelUnavailableDetail = serde_json::from_value(
                error
                    .detail
                    .clone()
                    .ok_or_else(|| format!("{what}: {expected_code} omitted detail (§12.1)"))?,
            )
            .map_err(|e| format!("{what}: detail is not ModelUnavailableDetail: {e}"))?;
            if detail.provider.is_empty()
                || (cause == AccountWaitCause::ModelUnknown
                    && detail.model.as_deref().unwrap_or_default().is_empty())
            {
                return Err(format!(
                    "{what}: incomplete ModelUnavailableDetail {detail:?}"
                ));
            }
        }
        if prompt_count(&session.route, &prompt).await? != 0
            || read_all(&session.route).await?.1.len() != before_len
            || models(case, &session.name).await? != before_models
        {
            return Err(format!("{what} stored the message or ran model work"));
        }
        if head(&session.route).await?.waiting_send.is_some() {
            return Err(format!("{what} left waiting_send on the head"));
        }
        supported.push((cause, code));
    }
    if supported.is_empty() {
        return Ok(inapplicable(
            "prepare_account_wait (no supported final cause)",
        ));
    }

    // A cause that turns up while a send already waits ends the wait
    // not_delivered with start_refused and its run error says why (§9.35).
    let Some((final_cause, final_code)) = supported
        .iter()
        .find(|(cause, _)| {
            *cause == AccountWaitCause::ModelUnknown
                || *cause == AccountWaitCause::ProviderNotSignedIn
        })
        .cloned()
        .or_else(|| supported.first().cloned())
    else {
        return Ok(Ending::Passed);
    };
    let switch_session = admitted_session(case, name).await?;
    if arm_one_waiting(case, &switch_session.name).await?.is_none() {
        return Ok(Ending::PassedWithInapplicableRule(
            "adapter cannot also arm an account wait to switch to a final cause".into(),
        ));
    }
    let prompt = case.mint.next("switch-prompt");
    let send_id = case.mint.next("switch-send");
    let params = params_with_wait(case, &switch_session, &prompt, &send_id, true);
    let first = send_ok(
        &switch_session,
        params.clone(),
        "send before cause turns final",
    )
    .await?;
    if first.state != send_states::PENDING {
        return Err(format!(
            "send over an account wait was not pending: {first:?}"
        ));
    }
    let before_models = models(case, &switch_session.name).await?;

    let Some(_new_code) = arm_account_wait(case, &switch_session.name, final_cause).await? else {
        let _ = release(case, &switch_session.name).await?;
        return Ok(Ending::PassedWithInapplicableRule(
            "checked final refusals at admission; adapter cannot switch an active account wait to a final cause".into(),
        ));
    };

    let mut ended = None;
    for _ in 0..MAX_POLLS {
        let status = status_of_params(case, &switch_session.route, &send_id, &params).await?;
        if status.state != send_states::PENDING {
            ended = Some(status);
            break;
        }
        case.subject.pause().await;
    }
    let Some(reply) = ended else {
        return Err(format!(
            "waiting send stayed pending after unchangeable cause {final_cause:?} turned up; \
             expected not_delivered with start_refused (§9.35)"
        ));
    };
    if reply.state != send_states::NOT_DELIVERED
        || reply.reason.as_deref() != Some(REASON_START_REFUSED)
        || reply.delivered.is_some()
        || reply.send_awaits.is_some()
    {
        return Err(format!(
            "ended wait must be not_delivered with start_refused and no send_awaits: {reply:?}"
        ));
    }
    let run_id = reply
        .run_id
        .as_deref()
        .ok_or("start_refused answer after a wait must carry run_id (§9)")?;
    let run = run_result(&switch_session.route, run_id).await?;
    if run.state != run_states::ERROR {
        return Err(format!(
            "run of start_refused send ended {} instead of error",
            run.state
        ));
    }
    let run_error = run
        .error
        .as_ref()
        .ok_or("error run of start_refused carries no error")?;
    if run_error.provider_code.is_empty() || errors::is_wait(&run_error.provider_code) {
        return Err(format!(
            "run error of start_refused must say why and never carry a wait code: {run_error:?}"
        ));
    }
    if (final_code == errors::MODEL_UNKNOWN || final_code == errors::PROVIDER_NOT_SIGNED_IN)
        && run_error.provider_code != final_code
    {
        return Err(format!(
            "run error provider_code is {}, expected {final_code} (§9 start_refused)",
            run_error.provider_code
        ));
    }
    if models(case, &switch_session.name).await? != before_models {
        return Err("start_refused run of a former waiting send made a model request".into());
    }
    if head(&switch_session.route).await?.waiting_send.is_some() {
        return Err("ended wait is still in session.head.waiting_send".into());
    }
    // Final for that send_id: re-sending answers the same not_delivered state.
    let again = send_ok(&switch_session, params, "resend after start_refused").await?;
    assert_same_send_state("resend of start_refused send", &again, &reply)?;
    Ok(Ending::Passed)
}

// 9. The invalid forms: refused invalid_params naming the field.
async fn invalid_refused<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let session = admitted_session(case, name).await?;
    let before_models = models(case, &session.name).await?;
    let before_len = read_all(&session.route).await?.1.len();
    let mut prompts = Vec::new();

    for (label, bad) in [
        ("false", json!(false)),
        ("null", Value::Null),
        ("string true", json!("true")),
        ("unknown word", json!("sometimes")),
        ("number 1", json!(1)),
        ("number 0", json!(0)),
        ("array", json!([])),
        ("array of true", json!([true])),
        ("object", json!({})),
    ] {
        let prompt = case.mint.next("invalid-wait-prompt");
        let send_id = case.mint.next("invalid-wait-send");
        let mut params = params_with_wait(case, &session, &prompt, &send_id, true);
        params[WAIT_FOR_ACCOUNT_FIELD] = bad;
        let what = format!("session.send with wait_for_account {label}");
        let error = expect_error(
            &what,
            call(&session.route, ops::SESSION_SEND, params).await?,
        )?;
        expect_field(
            &what,
            &error,
            errors::INVALID_PARAMS,
            WAIT_FOR_ACCOUNT_FIELD,
        )?;
        prompts.push(prompt);
    }

    // With the member, send_id is required also from senders that could
    // otherwise omit it: omitted and null both name send_id.
    for (label, send_id_value) in [("omitted", None), ("null", Some(Value::Null))] {
        let prompt = case.mint.next("no-id-prompt");
        let placeholder_id = case.mint.next("no-id-placeholder");
        let mut params = params_with_wait(case, &session, &prompt, &placeholder_id, true);
        let object = params.as_object_mut().expect("send params object");
        match send_id_value {
            None => {
                object.remove(SEND_ID_FIELD);
            }
            Some(value) => {
                object.insert(SEND_ID_FIELD.to_owned(), value);
            }
        }
        let what = format!("session.send with wait_for_account: true and {label} send_id");
        let error = expect_error(
            &what,
            call(&session.route, ops::SESSION_SEND, params).await?,
        )?;
        expect_field(&what, &error, errors::INVALID_PARAMS, SEND_ID_FIELD)?;
        prompts.push(prompt);
    }

    let messages = read_all(&session.route).await?.1;
    if messages.len() != before_len {
        return Err("an invalid wait_for_account send wrote to the transcript".into());
    }
    for prompt in &prompts {
        if holding(&messages, prompt) != 0 {
            return Err(format!("refused prompt {prompt:?} appears in transcript"));
        }
    }
    if models(case, &session.name).await? != before_models {
        return Err("an invalid wait_for_account send started model work".into());
    }
    Ok(Ending::Passed)
}

async fn hold_session<R: RunnerRoute>(
    route: &R,
    request: SessionHoldRequest,
) -> Result<SessionHoldReply, String> {
    let params = serde_json::to_value(request).map_err(|e| format!("hold request encode: {e}"))?;
    decode(
        "session.hold",
        expect_ok(
            "session.hold",
            call(route, ops::SESSION_HOLD, params).await?,
        )?,
    )
}

// 10. Taking the message back while it waits (session.retract).
async fn retract_while_waiting<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let session = admitted_session(case, name).await?;
    let Some((_cause, _code)) = arm_one_waiting(case, &session.name).await? else {
        return Ok(inapplicable("prepare_account_wait"));
    };
    let before_models = models(case, &session.name).await?;
    let prompt = case.mint.next("retract-prompt");
    let send_id = case.mint.next("retract-send");
    let params = params_with_wait(case, &session, &prompt, &send_id, true);
    let reply = send_ok(&session, params.clone(), "wait_for_account send to retract").await?;
    if reply.state != send_states::PENDING {
        return Err(format!("send before retract was not pending: {reply:?}"));
    }
    // §9.2: a pending reply carries submission_id exactly when retract is declared.
    let submission_id = reply
        .submission_id
        .clone()
        .filter(|id| !id.is_empty())
        .ok_or("runner declaring retract omitted submission_id on pending reply (§9.2)")?;
    let head_before = head(&session.route).await?;
    if head_before
        .waiting_send
        .as_ref()
        .map(|w| w.send_id.as_str())
        != Some(send_id.as_str())
    {
        return Err(format!(
            "waiting_send did not name the waiting send before retract: {:?}",
            head_before.waiting_send
        ));
    }

    let retract_params =
        serde_json::to_value(RetractRequest::new(&submission_id)).map_err(|e| e.to_string())?;
    let retracted: RetractReply = decode(
        "session.retract",
        expect_ok(
            "session.retract",
            call(&session.route, ops::SESSION_RETRACT, retract_params).await?,
        )?,
    )?;
    if retracted != RetractReply::Retracted {
        return Err(format!(
            "session.retract of waiting send answered {retracted:?}, not retracted"
        ));
    }
    if head(&session.route).await?.waiting_send.is_some() {
        return Err("retracted send is still in session.head.waiting_send".into());
    }
    let resend_error = expect_error(
        "re-sending a retracted wait_for_account send",
        call(&session.route, ops::SESSION_SEND, params).await?,
    )?;
    expect_code(
        "re-sending a retracted wait_for_account send",
        &resend_error,
        errors::SEND_RETRACTED,
    )?;

    // Even after the account becomes free, the withdrawn words never go out.
    let _ = release(case, &session.name).await?;
    for _ in 0..8 {
        case.subject.pause().await;
    }
    if models(case, &session.name).await? != before_models {
        return Err("retracted wait_for_account send went to the model after release".into());
    }
    if prompt_count(&session.route, &prompt).await? != 0 {
        return Err(
            "retracted wait_for_account send's prompt reached the transcript as delivered".into(),
        );
    }
    Ok(Ending::Passed)
}

// 11. expires_at_ms while it waits.
async fn expires_at_ms<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let describe = case.checked_describe().await?;
    if !describe.declares(cortexkit_role_llm_runner::capabilities::DELIVERY_ORDER)
        || !Mode::IdleStart.is_declared_by(&describe)
    {
        return Ok(Ending::Inapplicable(
            "expires_at_ms is only valid on a delivery_order list with idle_start (§9.7), which is not declared"
                .into(),
        ));
    }
    if case.subject.delivery_clock_now_ms().is_none() {
        return Ok(Ending::Inapplicable(
            "adapter supplies no controlled delivery clock (delivery_clock_now_ms)".into(),
        ));
    }

    let session = admitted_session(case, name).await?;
    let Some((cause, _code)) = arm_one_waiting(case, &session.name).await? else {
        return Ok(inapplicable("prepare_account_wait"));
    };
    let now = case
        .subject
        .delivery_clock_now_ms()
        .ok_or("delivery clock disappeared")?;
    let expires_at = now.saturating_add(30_000);
    let order = DeliveryOrder::new(vec![Mode::IdleStart]).with_expires_at_ms(expires_at);
    let prompt = case.mint.next("expiring-wait-prompt");
    let send_id = case.mint.next("expiring-wait-send");
    let mut params = case.params(&session, &prompt, &send_id, None);
    params
        .as_object_mut()
        .expect("send params object")
        .extend(order.to_send_members());
    params[WAIT_FOR_ACCOUNT_FIELD] = json!(true);

    let before_models = models(case, &session.name).await?;
    let first = send_ok(&session, params.clone(), "expiring wait_for_account send").await?;
    check_pending_with_awaits("expiring send while account limited", &first, cause)?;
    if head(&session.route).await?.waiting_send.is_none() {
        return Err("expiring waiting send missing from session.head.waiting_send".into());
    }

    case.subject
        .advance_retention_clock(&session.name, 90_000)
        .await
        .map_err(|e| format!("advance_retention_clock: {e}"))?;

    let mut expired = None;
    for _ in 0..MAX_POLLS {
        let status = status_of_params(case, &session.route, &send_id, &params).await?;
        if status.state == send_states::EXPIRED {
            expired = Some(status);
            break;
        }
        case.subject.pause().await;
    }
    let Some(reply) = expired else {
        return Err(
            "wait_for_account send with expires_at_ms did not end expired at its deadline while waiting"
                .into(),
        );
    };
    if reply.delivered.is_some() || reply.send_awaits.is_some() {
        return Err(format!(
            "expired reply carries delivery or send_awaits: {reply:?}"
        ));
    }
    if head(&session.route).await?.waiting_send.is_some() {
        return Err("expired send still in session.head.waiting_send".into());
    }
    if models(case, &session.name).await? != before_models
        || prompt_count(&session.route, &prompt).await? != 0
    {
        return Err("expired send was delivered or ran model work".into());
    }

    // Once the account later frees, the expired send still never goes out, and
    // a resend still answers {state: "expired"} (§9.7).
    if release(case, &session.name).await? {
        for _ in 0..6 {
            case.subject.pause().await;
        }
    }
    let resend = send_ok(
        &session,
        params.clone(),
        "resend of expired wait_for_account send",
    )
    .await?;
    if resend.state != send_states::EXPIRED {
        return Err(format!(
            "resend of expired send answered {resend:?}, not expired"
        ));
    }
    if models(case, &session.name).await? != before_models
        || prompt_count(&session.route, &prompt).await? != 0
    {
        return Err("expired send went out after the account became free".into());
    }
    Ok(Ending::Passed)
}

// 12. A chat on hold (session_hold declared too).
async fn session_hold_case<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let session = admitted_session(case, name).await?;
    let installed = hold_session(
        &session.route,
        SessionHoldRequest::new(true, 1).with_reason("quiet_hours"),
    )
    .await?;
    if !installed.state.on {
        return Err("session.hold did not turn the hold on".into());
    }
    let before_models = models(case, &session.name).await?;
    let Some((_cause, _code)) = arm_one_waiting(case, &session.name).await? else {
        let _ = hold_session(&session.route, SessionHoldRequest::new(false, 2)).await;
        return Ok(inapplicable("prepare_account_wait"));
    };
    let prompt = case.mint.next("hold-wait-prompt");
    let send_id = case.mint.next("hold-wait-send");
    let params = params_with_wait(case, &session, &prompt, &send_id, true);
    let first = send_ok(
        &session,
        params.clone(),
        "wait_for_account send on held chat",
    )
    .await?;
    if first.state != send_states::PENDING {
        return Err(format!(
            "wait_for_account send on a held chat must be accepted pending (§9.34/§9.35): {first:?}"
        ));
    }

    // During a hold the send waits for the hold's end, so the head doesn't show it
    // as waiting for an account. Off the hold it does, since the same moment each time.
    let mut since = None;
    for rev in [2, 4] {
        if head(&session.route).await?.waiting_send.is_some() {
            return Err("session.head shows waiting_send while the chat is on hold (§9.35)".into());
        }
        hold_session(&session.route, SessionHoldRequest::new(false, rev)).await?;
        // A send accepted during the hold may not ask for an account until after it.
        let mut observed_since = None;
        for _ in 0..MAX_POLLS {
            if let Some(waiting) = head(&session.route)
                .await?
                .waiting_send
                .filter(|waiting| waiting.send_id == send_id)
            {
                observed_since = Some(waiting.since_ms);
                break;
            }
            case.subject.pause().await;
        }
        let observed_since = observed_since
            .ok_or("waiting_send didn't come back after the hold although no account is free")?;
        if since
            .replace(observed_since)
            .is_some_and(|previous| previous != observed_since)
        {
            return Err("a hold changed waiting_send.since_ms (§9.35)".into());
        }
        hold_session(&session.route, SessionHoldRequest::new(true, rev + 1)).await?;
    }

    // Free the account while the hold is still on: the chat must stay quiet.
    let released = release(case, &session.name).await?;
    if released {
        for _ in 0..8 {
            case.subject.pause().await;
            if models(case, &session.name).await? != before_models {
                let _ = hold_session(&session.route, SessionHoldRequest::new(false, 6)).await;
                return Err(
                    "wait_for_account send started a model request during session_hold once account freed (§9.35)"
                        .into(),
                );
            }
            let status = status_of_params(case, &session.route, &send_id, &params).await?;
            if status.state != send_states::PENDING {
                let _ = hold_session(&session.route, SessionHoldRequest::new(false, 6)).await;
                return Err(format!(
                    "wait_for_account send left pending during session_hold: {status:?}"
                ));
            }
        }
    }

    // Lifting the hold with the account now free lets the send go out by itself.
    let lifted = hold_session(&session.route, SessionHoldRequest::new(false, 6)).await?;
    if lifted.state.on {
        return Err("session.hold did not turn the hold off".into());
    }
    if !released {
        return Ok(Ending::PassedWithInapplicableRule(
            "checked pending during hold; adapter cannot release account state to check wake after hold".into(),
        ));
    }
    wait_delivered_state(case, &session, &prompt, &send_id, &params).await?;
    if models(case, &session.name).await? != before_models + 1 {
        return Err("send after hold lifted did not make exactly one model request".into());
    }
    if head(&session.route).await?.waiting_send.is_some() {
        return Err("waiting_send still on head after send ran after hold".into());
    }
    Ok(Ending::Passed)
}
