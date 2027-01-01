//! Adapter-side account-wait fixture and deliberate defects for the
//! `wait_for_account` cases (CONTRACT §9.35).
//!
//! All session-side behaviour is confined to sessions whose name starts with
//! `cf-wait_for_account` on a module declaring `wait_for_account`, so no other
//! case's sessions change behaviour when the group is declared.

use super::*;
use cortexkit_role_llm_runner::{
    awaits::{AwaitAction, AwaitPerson},
    run::{RunError, RunReason},
    send::{REASON_ROUTING_REFUSED, REASON_START_REFUSED},
    wait_for_account::{WaitingSend, WAIT_FOR_ACCOUNT_FIELD},
};
use cortexkit_role_llm_runner_conformance::AccountWaitCause;
use cortexkit_role_llm_runner_conformance::RecordingRoutingPeer;

/// One armed account-admission state on a session, kept in the shared
/// `World` so it survives a fake module restart like routing/vault state.
#[derive(Clone, Debug)]
struct Armed {
    cause: AccountWaitCause,
    code: String,
}

/// Shared fixture state behind `World::wait_account`.
#[derive(Default)]
pub(super) struct Fixture {
    armed: BTreeMap<String, Armed>,
    refused_keys: BTreeSet<String>,
    double_fired: BTreeSet<String>,
    head_reads_after_hold: BTreeMap<(String, u64), usize>,
}

pub(super) fn fault(world: &World, session: &str) -> Option<&'static str> {
    world
        .defects
        .wait_for_account
        .and_then(|(case, fault)| session.starts_with(&format!("cf-{case}-")).then_some(fault))
}

fn active(world: &World, session: &str) -> bool {
    world.serves(groups::WAIT_FOR_ACCOUNT) && session.starts_with("cf-wait_for_account")
}

fn starts_plain_runs(world: &World, session: &str) -> bool {
    fault(world, session).is_some_and(|variant| variant.starts_with("plain_run_"))
}

/// Plain queue sends on this case's sessions go through the durable idle
/// queue once the session is admitted, like the hold and refusal fixtures.
pub(super) fn queue_in_order(world: &World, session: &str, admitted: bool) -> bool {
    admitted && active(world, session)
}

/// Fault only: deliver `wait_for_account` sends while the session hold is on.
pub(super) fn break_hold(world: &World, session: &str) -> bool {
    active(world, session) && fault(world, session) == Some("runs_on_hold_when_account_frees")
}

/// Raw `wait_for_account` parameter checks, before the unkeyed-send branch
/// that would otherwise turn a missing `send_id` into `scope_owner_mismatch`
/// for an owner. Returns a refusal `Reply` when refused.
pub(super) fn check_raw(world: &World, session: &str, params: &Value) -> Option<Reply> {
    if !world.serves(groups::WAIT_FOR_ACCOUNT) {
        return None;
    }
    let object = params.as_object()?;
    if !object.contains_key(WAIT_FOR_ACCOUNT_FIELD) {
        return None;
    }
    let field = cortexkit_role_llm_runner::wait_for_account::check_params(object).err()?;
    match fault(world, session) {
        Some("accept_invalid_member") if field == WAIT_FOR_ACCOUNT_FIELD => None,
        Some("invalid_wrong_field") if field == WAIT_FOR_ACCOUNT_FIELD => Some(invalid("prompt")),
        Some("missing_id_wrong_code")
            if field == cortexkit_role_llm_runner::send_status::SEND_ID_FIELD =>
        {
            Some(refuse(errors::SCOPE_OWNER_MISMATCH, None))
        }
        _ => Some(invalid(field)),
    }
}

fn wants_member(queued: &Queued) -> bool {
    queued.request.get(WAIT_FOR_ACCOUNT_FIELD) == Some(&Value::Bool(true))
}

fn armed_wait(fixture: &Fixture, session: &str) -> Option<Armed> {
    fixture
        .armed
        .get(session)
        .filter(|armed| armed.cause.can_wait())
        .cloned()
}

/// The account-wait `RunAwaits` a `wait_for_account` send carries while its
/// account cause is armed (outside a session hold, which `session_hold`
/// answers first).
fn account_awaits(world: &World, session: &str, queued: &Queued) -> Option<RunAwaits> {
    if !wants_member(queued) {
        return None;
    }
    let armed = armed_wait(&world.wait_account.lock().unwrap(), session)?;
    if fault(world, session) == Some("omits_awaits") {
        return None;
    }
    let mut wait = account_wait(armed.cause, queued.wait_since_ms)?;
    if fault(world, session) == Some("drops_next_ms") {
        wait.next_ms = None;
    }
    Some(wait)
}

fn account_wait(cause: AccountWaitCause, since: u64) -> Option<RunAwaits> {
    let wait = match cause {
        AccountWaitCause::AccountLimit { next_ms } => {
            let mut w = RunAwaits::new(AwaitParty::Runner, since);
            w.reason = Some(RunReason::AccountLimit);
            w.next_ms = next_ms;
            w
        }
        AccountWaitCause::AccountFree => {
            let mut w = RunAwaits::new(AwaitParty::Runner, since);
            w.reason = Some(RunReason::AccountFree);
            w
        }
        AccountWaitCause::ConcurrencyFull { next_ms } => {
            let mut w = RunAwaits::new(AwaitParty::Runner, since);
            w.reason = Some(RunReason::ConcurrencyFull);
            w.next_ms = next_ms;
            w
        }
        AccountWaitCause::RoutingHold { next_ms } => {
            let mut w = RunAwaits::new(AwaitParty::Runner, since);
            w.reason = Some(RunReason::RoutingHold);
            w.next_ms = next_ms;
            w
        }
        AccountWaitCause::SignInEnded => {
            let mut w = RunAwaits::new(AwaitParty::Person, since);
            w.reason = Some(RunReason::AuthRequired);
            w.person = Some(AwaitPerson::new(AwaitAction::SignIn));
            w
        }
        AccountWaitCause::ModelUnknown
        | AccountWaitCause::ProviderNotSignedIn
        | AccountWaitCause::RoutingFinal => return None,
        _ => return None,
    };
    Some(wait)
}

/// The `send_awaits` the runner would serve for this pending submission now,
/// shared by `session.send`/`send_status` and `session.head`'s `waiting_send`
/// so the two never drift apart.
fn current_send_awaits(world: &World, sess: &Sess, queued: &Queued) -> Option<RunAwaits> {
    if queued.state != "pending" {
        return None;
    }
    session_hold::held_awaits(world, sess).or_else(|| account_awaits(world, &sess.name, queued))
}

pub(super) fn queued_answer(
    world: &World,
    sess: &Sess,
    queued: &Queued,
    answer: OrderedAnswer,
) -> Option<Reply> {
    if !active(world, &sess.name) {
        return None;
    }
    if starts_plain_runs(world, &sess.name) {
        if let Some(run) = queued.delivery.as_ref().and_then(|d| sess.run(&d.run_id)) {
            if run.state == "paused" {
                if answer == OrderedAnswer::First
                    && fault(world, &sess.name) == Some("plain_run_id_on_status")
                {
                    return Some(respond(
                        SendReply::new(send_states::PENDING).with_submission_id(&queued.send_id),
                    ));
                }
                return Some(respond(
                    SendReply::new(send_states::PAUSED).with_run_id(&run.run_id),
                ));
            }
        }
    }
    if queued.state == "not_delivered" {
        let reason = queued
            .not_delivered_reason
            .as_deref()
            .unwrap_or(REASON_START_REFUSED);
        let mut reply = SendReply::new(send_states::NOT_DELIVERED).with_reason(reason);
        if let Some(delivery) = &queued.delivery {
            reply = reply.with_run_id(&delivery.run_id);
        }
        return Some(respond(reply));
    }
    if let Some(awaits) = current_send_awaits(world, sess, queued) {
        return Some(respond(
            SendReply::new(send_states::PENDING)
                .with_submission_id(&queued.send_id)
                .with_send_awaits(awaits),
        ));
    }
    None
}

pub(super) fn with_waiting_send(world: &World, sess: &Sess, mut head: HeadMeta) -> HeadMeta {
    if !world.serves(groups::WAIT_FOR_ACCOUNT) {
        return head;
    }
    let session = &sess.name;
    let fault = fault(world, session);
    if active(world, session) && fault == Some("head_omits_waiting_send") {
        return head;
    }
    let on_hold = sess.turn_hold.as_ref().is_some_and(|(hold, _)| hold.on);
    if on_hold && fault != Some("head_shows_during_hold") {
        return head;
    }
    if fault == Some("plain_run_shows_in_head") {
        if let Some((queued, wait)) = sess.ordered.values().find_map(|queued| {
            let run = sess.run(&queued.delivery.as_ref()?.run_id)?;
            (run.state == "paused").then_some((queued, run.awaits.as_ref()?))
        }) {
            return head.with_waiting_send(WaitingSend::new(
                queued.send_id.clone(),
                queued.wait_since_ms,
                wait.clone(),
            ));
        }
    }
    let keep_delivered = active(world, session) && fault == Some("head_keeps_after_run");
    let candidates: Vec<&Queued> = sess
        .queue
        .iter()
        .filter_map(|id| sess.ordered.get(id))
        .filter(|queued| {
            if !wants_member(queued) || queued.state == "retracted" {
                return false;
            }
            if keep_delivered {
                return queued.state == "pending" || queued.state == "delivered";
            }
            queued.state == "pending"
                && armed_wait(&world.wait_account.lock().unwrap(), session).is_some()
        })
        .collect();
    let chosen = if fault == Some("head_shows_newest") {
        candidates.last().copied()
    } else {
        candidates.first().copied()
    };
    if let Some(queued) = chosen {
        if fault == Some("head_delayed_after_hold") {
            if let Some((hold, _)) = &sess.turn_hold {
                let mut fixture = world.wait_account.lock().unwrap();
                let reads = fixture
                    .head_reads_after_hold
                    .entry((session.clone(), hold.rev))
                    .or_default();
                *reads += 1;
                if *reads <= 3 {
                    return head;
                }
            }
        }
        let awaits = current_send_awaits(world, sess, queued).unwrap_or_else(|| {
            let mut fallback = RunAwaits::new(AwaitParty::Runner, queued.wait_since_ms);
            fallback.reason = Some(RunReason::AccountLimit);
            fallback
        });
        let mut since_ms = queued.wait_since_ms;
        if fault == Some("hold_restarts_since") {
            since_ms += sess.turn_hold.as_ref().map_or(0, |(hold, _)| hold.rev);
        }
        head = head.with_waiting_send(WaitingSend::new(queued.send_id.clone(), since_ms, awaits));
    }
    head
}

fn run_error_value(cause: AccountWaitCause, code: &str) -> Value {
    let class = match cause {
        AccountWaitCause::AccountLimit { .. }
        | AccountWaitCause::AccountFree
        | AccountWaitCause::ConcurrencyFull { .. }
        | AccountWaitCause::RoutingHold { .. } => "transient",
        _ => "permanent",
    };
    let mut error = RunError::new(
        class,
        format!("Run refused before first step: {code}"),
        code,
    );
    if matches!(
        cause,
        AccountWaitCause::ModelUnknown | AccountWaitCause::ProviderNotSignedIn
    ) {
        error.detail = Some(json!({"provider": FAKE_PROVIDER, "model": FAKE_MODEL}));
    }
    serde_json::to_value(error).expect("run error serializes")
}

fn refusal_detail(code: &str) -> Option<Value> {
    match code {
        errors::MODEL_UNKNOWN => Some(
            serde_json::to_value(
                errors::ModelUnavailableDetail::new(FAKE_PROVIDER).with_model(FAKE_MODEL),
            )
            .unwrap(),
        ),
        errors::PROVIDER_NOT_SIGNED_IN => {
            Some(serde_json::to_value(errors::ModelUnavailableDetail::new(FAKE_PROVIDER)).unwrap())
        }
        errors::ACCOUNT_SELECTION_FINAL => Some(json!({"routing_code": "account_not_authorized"})),
        _ => None,
    }
}

fn has_pending_turn_ahead(sess: &Sess) -> bool {
    sess.queue.iter().any(|id| {
        sess.ordered.get(id).is_some_and(|queued| {
            queued.state == "pending" && queued.modes.contains(&Mode::IdleStart)
        })
    })
}

/// Admission check for a NEW `send_id` entering `ordered_send` on a
/// `wait_for_account` session. Repeats of already-accepted `send_id`s were
/// already handled by `earlier` in `ordered_send` and never reach here.
pub(super) fn admit_new_ordered(
    module: &Module,
    session: &str,
    sess: &Sess,
    request: &SendRequest,
    caller: &str,
) -> Result<Option<Reply>, Killed> {
    let world = &module.world;
    if !active(world, session) {
        return Ok(None);
    }
    if let Some(peer) = first_question_peer(world, session) {
        if fault(world, session) == Some("store_first") {
            return Ok(None);
        }
        let answer = ask(&peer, session, &request.send_id, "early");
        if answer.is_err() && fault(world, session) == Some("rekeys_unanswered") {
            let _ = ask(&peer, session, &request.send_id, "durable");
        }
        // The run starts on the account of the run before it (§12.1): allowed
        // without an answer, never against a refusal.
        match fault(world, session) {
            Some("earlier_choice_when_lost") if answer.is_err() => return Ok(None),
            Some("earlier_choice_against_refusal") if answer.is_ok() => return Ok(None),
            _ => {}
        }
        let error = match answer {
            Ok(answer) if answer["error"]["code"] == "account_pool_exhausted" => {
                world.wait_account.lock().unwrap().armed.insert(
                    session.into(),
                    Armed {
                        cause: AccountWaitCause::AccountLimit {
                            next_ms: answer["error"]["detail"]["reset_at_ms"].as_u64(),
                        },
                        code: errors::ACCOUNT_LIMIT_EXHAUSTED.into(),
                    },
                );
                return Ok(None);
            }
            Ok(answer) => answer["error"]["code"]
                .as_str()
                .unwrap_or("account_selection_refused")
                .to_owned(),
            Err(_) => "account_selection_refused".into(),
        };
        return Ok(Some(refuse(&error, None)));
    }
    let fault = fault(world, session);
    let with_member = request.wait_for_account();
    let key = format!("{caller} {}", request.send_id);
    let armed = world
        .wait_account
        .lock()
        .unwrap()
        .armed
        .get(session)
        .cloned();

    // Fault: a refused send_id is remembered and refused again on a later repeat.
    if with_member
        && fault == Some("refusal_sticks_on_repeat")
        && world
            .wait_account
            .lock()
            .unwrap()
            .refused_keys
            .contains(&key)
    {
        let code = armed
            .as_ref()
            .map_or(errors::ACCOUNT_LIMIT_EXHAUSTED, |a| a.code.as_str());
        return Ok(Some(refuse(code, refusal_detail(code))));
    }

    let Some(armed) = armed else {
        return Ok(None);
    };
    if !armed.cause.can_wait() {
        if with_member && fault == Some("final_waits_instead") {
            return Ok(None);
        }
        let code = if fault == Some("final_wrong_code") {
            errors::ACCOUNT_LIMIT_EXHAUSTED
        } else {
            armed.code.as_str()
        };
        if !with_member && fault == Some("refused_send_written") {
            write_refused_prompt(module, session, request)?;
        }
        world.wait_account.lock().unwrap().refused_keys.insert(key);
        return Ok(Some(refuse(code, refusal_detail(code))));
    }

    if with_member {
        return Ok(None);
    }
    // A later send without the member behind an already-waiting send is not
    // refused for the account while it waits there. Without anything ahead
    // its own turn is due now; a runner can refuse it or start a paused run.
    let behind_waiting = has_pending_turn_ahead(sess);
    if behind_waiting && fault != Some("refuse_later_plain") {
        return Ok(None);
    }
    if fault == Some("absent_accepts_pending") || starts_plain_runs(world, session) {
        return Ok(None);
    }
    let code = if fault == Some("absent_wrong_refusal_code") {
        errors::ACCOUNT_SELECTION_FINAL
    } else {
        armed.code.as_str()
    };
    if fault == Some("refused_send_written") {
        write_refused_prompt(module, session, request)?;
    }
    world.wait_account.lock().unwrap().refused_keys.insert(key);
    Ok(Some(refuse(code, refusal_detail(code))))
}

/// Fault only: store the refused prompt in the transcript before refusing.
fn write_refused_prompt(
    module: &Module,
    session: &str,
    request: &SendRequest,
) -> Result<(), Killed> {
    let sess = module.sessions.lock().unwrap()[session].clone();
    let run_id = format!("run-{}", sess.runs.len() + 1);
    module.commit(
        session,
        json!({"kind": "send", "send_id": format!("refused-{}", request.send_id),
                "prompt": request.prompt_text(), "delivery": groups::QUEUE,
                "run_id": run_id, "admitted": false, "sender": request.send_id}),
    )?;
    module.commit(
        session,
        json!({"kind": "terminal", "run_id": run_id, "state": "cancelled"}),
    )
}

/// Re-send of an `earlier` `ordered` entry. The member is not part of payload
/// identity (`wait_for_account` removed beside `expires_at_ms` by caller);
/// this hook only injects the stored-member loss fault.
pub(super) fn repeat_fault(
    module: &Module,
    session: &str,
    sess: &Sess,
    queued: &Queued,
    params: &Value,
) -> Option<Reply> {
    if !active(&module.world, session)
        || fault(&module.world, session) != Some("repeat_loses_stored_member")
        || queued.request.get(WAIT_FOR_ACCOUNT_FIELD) == params.get(WAIT_FOR_ACCOUNT_FIELD)
    {
        return None;
    }
    let mut replacement = queued.clone();
    replacement.request = params.clone();
    Some(module.ordered_answer(session, sess, &replacement, OrderedAnswer::Resend))
}

pub(super) enum Gate {
    Proceed,
    Hold,
    Skip,
    Refuse { reason: &'static str, error: Value },
}

pub(super) fn idle_candidate(world: &World, session: &str, queued: &Queued) -> bool {
    if queued.state == "pending" {
        return true;
    }
    if !active(world, session) || !wants_member(queued) {
        return false;
    }
    (queued.state == "expired" && fault(world, session) == Some("delivers_after_expiry"))
        || (queued.state == "retracted" && fault(world, session) == Some("retract_still_sends"))
}

pub(super) fn retract_fault(world: &World, session: &str, _params: &Value) -> Option<Reply> {
    if active(world, session) && fault(world, session) == Some("retract_not_retracted") {
        return Some(respond(
            cortexkit_role_llm_runner::retract::RetractReply::NotPending,
        ));
    }
    None
}

pub(super) fn expire(
    module: &Module,
    session: &str,
    id: &str,
    queued: &Queued,
) -> Result<bool, Killed> {
    if active(&module.world, session) && wants_member(queued) {
        match fault(&module.world, session) {
            Some("ignores_expiry") if queued.state == "pending" => return Ok(false),
            Some("delivers_after_expiry") if queued.state == "expired" => return Ok(false),
            _ => {}
        }
    }
    module.expire(session, id, queued)
}

pub(super) fn idle_start_gate(module: &Module, session: &str, queued: &Queued) -> Gate {
    let world = &module.world;
    if !active(world, session) {
        return Gate::Proceed;
    }
    let fault = fault(world, session);
    let member = wants_member(queued);
    if let Some(peer) = first_question_peer(world, session) {
        // It runs on the earlier choice, so routing isn't asked for this run again.
        if fault.is_some_and(|f| f.starts_with("earlier_choice_")) {
            return Gate::Proceed;
        }
        let asked = peer
            .calls()
            .iter()
            .filter(|call| call.method == "route.account_for")
            .count();
        let stage = match (fault, asked) {
            (Some("retired_id"), 2..) => "early",
            (Some("retired_after_restart"), _) if module.replayed.load(Ordering::SeqCst) => "early",
            _ => "durable",
        };
        return match ask(&peer, session, &queued.send_id, stage) {
            Ok(reply) if reply.get("error").is_none() => Gate::Proceed,
            Ok(reply) if reply["error"]["code"] == "account_pool_exhausted" => {
                world.wait_account.lock().unwrap().armed.insert(
                    session.into(),
                    Armed {
                        cause: AccountWaitCause::AccountLimit {
                            next_ms: reply["error"]["detail"]["reset_at_ms"].as_u64(),
                        },
                        code: errors::ACCOUNT_LIMIT_EXHAUSTED.into(),
                    },
                );
                Gate::Hold
            }
            _ => Gate::Hold,
        };
    }

    if fault == Some("later_plain_starts_ahead") {
        return if member { Gate::Skip } else { Gate::Proceed };
    }
    if fault == Some("later_plain_waits_past_refusal")
        && module
            .world
            .pre_step_refusals
            .lock()
            .unwrap()
            .contains(session)
    {
        return Gate::Hold;
    }
    if fault == Some("absent_accepts_pending") && !member {
        return Gate::Hold;
    }

    let armed = world
        .wait_account
        .lock()
        .unwrap()
        .armed
        .get(session)
        .cloned();
    let Some(armed) = armed else {
        return Gate::Proceed;
    };
    if !armed.cause.can_wait() {
        if fault == Some("final_waits_instead") || (fault == Some("never_ends_on_change") && member)
        {
            return Gate::Hold;
        }
        return Gate::Refuse {
            reason: REASON_START_REFUSED,
            error: run_error_value(armed.cause, &armed.code),
        };
    }
    if member {
        if matches!(
            fault,
            Some("starts_instead_of_waiting") | Some("sends_without_release")
        ) {
            return Gate::Proceed;
        }
        return Gate::Hold;
    }
    if starts_plain_runs(world, session) {
        return Gate::Proceed;
    }
    Gate::Refuse {
        reason: REASON_ROUTING_REFUSED,
        error: run_error_value(armed.cause, &armed.code),
    }
}

pub(super) fn first_question_peer(world: &World, session: &str) -> Option<RecordingRoutingPeer> {
    session
        .starts_with("cf-wait_for_account_first_")
        .then(|| world.routing_peers.lock().unwrap().get(session).cloned())
        .flatten()
}

pub(super) fn retry_first_questions(module: &Module, seen: &mut BTreeSet<String>) {
    let names: Vec<_> = module
        .world
        .routing_peers
        .lock()
        .unwrap()
        .keys()
        .filter(|name| name.starts_with("cf-wait_for_account_first_"))
        .cloned()
        .collect();
    for session in names {
        if module.sessions.lock().unwrap().contains_key(&session) && seen.insert(session.clone()) {
            let _ = module.deliver_idle(&session);
        }
    }
}

fn ask(
    peer: &RecordingRoutingPeer,
    session: &str,
    send: &str,
    stage: &str,
) -> Result<Value, HarnessError> {
    peer.request(
        "fake-runner",
        "route.account_for",
        json!({
            "provider": FAKE_PROVIDER,
            "model": FAKE_MODEL,
            "conversation_key":session,
            "admission_id":format!("{send}-{stage}")
        }),
    )
}

/// End a queued submission as `not_delivered` with `reason` after recording
/// its own allocated run ending `error` before any model step.
pub(super) fn commit_refused_start(
    module: &Module,
    session: &str,
    id: &str,
    queued: &Queued,
    reason: &str,
    error: &Value,
) -> Result<(), Killed> {
    let runs_len = module.sessions.lock().unwrap()[session].runs.len();
    let run_id = format!("run-{}", runs_len + 1);
    module.commit(
        session,
        json!({ "kind": "order_end", "id": id, "state": "not_delivered",
                "run_id": run_id, "reason": reason }),
    )?;
    module.commit(
        session,
        json!({ "kind": "send", "send_id": format!("order:{id}"), "prompt": queued.text,
                "attribution": queued.attribution,
                "attachment_parts": attachments::queued_parts(module, session, &queued.request),
                "delivery": groups::QUEUE, "run_id": run_id, "admitted": false,
                "cause": queued.send_id, "sender": queued.sender,
                "client_message_id": queued.request["client_message_id"],
                "service_tier": Value::Null,
                "delivered_as": { "mode": order::modes::IDLE_START } }),
    )?;
    module.commit(
        session,
        json!({"kind": "terminal", "run_id": run_id, "state": "error",
               "reason": "provider_error", "error": error}),
    )
}

/// A runner that starts turns immediately can pause a plain send at its first step.
pub(super) fn pause_plain_run(
    module: &Module,
    session: &str,
    run_id: &str,
    queued: &Queued,
) -> Result<bool, Killed> {
    if wants_member(queued) || !starts_plain_runs(&module.world, session) {
        return Ok(false);
    }
    let armed = armed_wait(&module.world.wait_account.lock().unwrap(), session);
    let Some(wait) = armed.and_then(|armed| account_wait(armed.cause, queued.wait_since_ms)) else {
        return Ok(false);
    };
    module.commit(session, json!({
        "kind": "routing_pause", "run_id": run_id, "state": "paused", "reason": "account_limit", "awaits": wait,
    }))?;
    Ok(true)
}

pub(super) fn plain_run_result(world: &World, session: &str, run: &RunRec, result: &mut RunResult) {
    if run.state != "paused" || !starts_plain_runs(world, session) {
        return;
    }
    let variant = fault(world, session);
    if variant != Some("plain_run_omits_awaits") {
        result.awaits.clone_from(&run.awaits);
    }
    if variant == Some("plain_run_ends_early") {
        // Change only the reported state so the terminal check is tested independently.
        result.state = "cancelled".into();
    }
}

/// Fault only: after the first run finishes when the account comes free,
/// drive one extra duplicate run of the same words.
pub(super) fn after_idle_drive(module: &Module, session: &str, id: &str) -> Result<(), Killed> {
    let world = &module.world;
    if !active(world, session)
        || !matches!(
            fault(world, session),
            Some("sends_twice_when_free" | "plain_run_sends_twice")
        )
    {
        return Ok(());
    }
    let key = format!("{session} {id}");
    if !world.wait_account.lock().unwrap().double_fired.insert(key) {
        return Ok(());
    }
    let sess = module.sessions.lock().unwrap()[session].clone();
    let Some(queued) = sess.ordered.get(id).cloned() else {
        return Ok(());
    };
    let run_id = format!("run-{}", sess.runs.len() + 1);
    module.commit(
        session,
        json!({ "kind": "send", "send_id": format!("order:{id}-dup"), "prompt": queued.text,
                "attribution": queued.attribution,
                "delivery": groups::QUEUE, "run_id": run_id, "admitted": false,
                "cause": queued.send_id, "sender": queued.sender }),
    )?;
    module.drive(session, &run_id)
}

fn alive_modules(subject: &FakeSubject) -> Vec<Arc<Module>> {
    subject
        .modules
        .lock()
        .unwrap()
        .iter()
        .filter(|module| module.alive.load(Ordering::SeqCst))
        .cloned()
        .collect()
}

fn apply_state_to_modules(subject: &FakeSubject, session: &str) -> Result<(), Killed> {
    for module in alive_modules(subject) {
        let sess = module.sessions.lock().unwrap().get(session).cloned();
        let Some(sess) = sess else {
            continue;
        };
        let armed = module
            .world
            .wait_account
            .lock()
            .unwrap()
            .armed
            .get(session)
            .cloned();
        if armed.is_none() && starts_plain_runs(&module.world, session) {
            for (id, queued) in &sess.ordered {
                if let Some(run) = queued.delivery.as_ref().and_then(|d| sess.run(&d.run_id)) {
                    if run.state == "paused" {
                        let run_id = &run.run_id;
                        module.commit(
                            session,
                            json!({
                                "kind": "routing_resume", "run_id": run_id, "state": "active",
                            }),
                        )?;
                        module.drive(session, run_id)?;
                        after_idle_drive(&module, session, id)?;
                    }
                }
            }
        }
        if let Some(armed) = armed.filter(|armed| !armed.cause.can_wait()) {
            if fault(&module.world, session) != Some("never_ends_on_change") {
                let ids: Vec<(String, Queued)> = sess
                    .queue
                    .iter()
                    .filter_map(|id| {
                        let q = sess.ordered.get(id)?;
                        (q.state == "pending" && wants_member(q)).then(|| (id.clone(), q.clone()))
                    })
                    .collect();
                for (id, queued) in ids {
                    commit_refused_start(
                        &module,
                        session,
                        &id,
                        &queued,
                        REASON_START_REFUSED,
                        &run_error_value(armed.cause, &armed.code),
                    )?;
                }
            }
        }
        module.deliver_idle(session)?;
    }
    Ok(())
}

pub(super) fn prepare(
    subject: &FakeSubject,
    session: &str,
    cause: AccountWaitCause,
) -> Result<Option<String>, HarnessError> {
    if !subject.account_wait_fixture || !subject.capabilities.contains(&Capability::WaitForAccount)
    {
        return Ok(None);
    }
    let code = match cause {
        AccountWaitCause::AccountLimit { .. } | AccountWaitCause::AccountFree => {
            errors::ACCOUNT_LIMIT_EXHAUSTED
        }
        AccountWaitCause::ConcurrencyFull { .. } => errors::CONCURRENCY_FULL,
        AccountWaitCause::RoutingHold { .. } => errors::ACCOUNT_SELECTION_REFUSED,
        // This fixture drives send-time refusals; a renewable ended sign-in
        // pauses rather than refusing here, so the kit skips that cause live.
        AccountWaitCause::SignInEnded => return Ok(None),
        AccountWaitCause::ModelUnknown => errors::MODEL_UNKNOWN,
        AccountWaitCause::ProviderNotSignedIn => errors::PROVIDER_NOT_SIGNED_IN,
        AccountWaitCause::RoutingFinal => errors::ACCOUNT_SELECTION_FINAL,
        _ => return Ok(None),
    };
    let world = subject.world();
    world.wait_account.lock().unwrap().armed.insert(
        session.to_owned(),
        Armed {
            cause,
            code: code.to_owned(),
        },
    );
    apply_state_to_modules(subject, session)
        .map_err(|_| HarnessError::new("runner killed while arming account state"))?;
    Ok(Some(code.to_owned()))
}

pub(super) fn release(subject: &FakeSubject, session: &str) -> Result<bool, HarnessError> {
    if !subject.account_wait_fixture || !subject.capabilities.contains(&Capability::WaitForAccount)
    {
        return Ok(false);
    }
    // Two faults keep the cause armed after the adapter says it released.
    let keeps_armed = matches!(
        fault(&subject.world(), session),
        Some("never_sends_when_free") | Some("hold_off_still_held")
    );
    if !keeps_armed {
        subject
            .world()
            .wait_account
            .lock()
            .unwrap()
            .armed
            .remove(session);
    }
    apply_state_to_modules(subject, session)
        .map_err(|_| HarnessError::new("runner killed while releasing account state"))?;
    Ok(true)
}
