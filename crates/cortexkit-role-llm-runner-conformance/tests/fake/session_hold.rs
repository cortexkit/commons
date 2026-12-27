use super::*;

use cortexkit_role_llm_runner::{
    run::{RunError, RunReason},
    send::REASON_START_REFUSED,
    session_hold::{apply, check_request, SessionHoldReply, SessionHoldState},
};

pub(super) fn is_on(sess: &Sess) -> bool {
    sess.turn_hold.as_ref().is_some_and(|(hold, _)| hold.on)
}

pub(super) fn handle(
    module: &Module,
    stamp: &RouteStamp,
    session: &str,
    params: &Value,
) -> Result<Reply, Killed> {
    let Some(params) = params.as_object() else {
        return Ok(invalid("params"));
    };
    let request = match check_request(params) {
        Ok(request) => request,
        Err(field) => return Ok(invalid(&field)),
    };
    let Some(sess) = module.sessions.lock().unwrap().get(session).cloned() else {
        return Ok(refuse("session_not_found", None));
    };
    let fault = module.world.defects.session_hold;
    if stamp.principal != sess.owner && fault != Some("admit_stranger") {
        return Ok(refuse("not_session_owner", None));
    }
    let current = sess
        .turn_hold
        .as_ref()
        .map(|(hold, _)| hold.clone())
        .unwrap_or_else(|| SessionHoldState::new(false, 0));
    let (mut state, mut changed) = apply(&current, &request);
    if session.starts_with("cf-session-hold-revision-")
        && ((fault == Some("accept_equal") && request.rev == current.rev)
            || (fault == Some("accept_lower") && request.rev < current.rev))
    {
        state = SessionHoldState::new(request.on, request.rev);
        changed = true;
    }
    let waiting = sess
        .ordered
        .values()
        .filter(|queued| queued.state == "pending" && queued.modes.contains(&Mode::IdleStart))
        .count() as u64;
    if changed {
        module.commit(
            session,
            json!({"kind": "session_hold", "hold": state, "since_ms": 1_000}),
        )?;
        if !state.on {
            module.deliver_idle(session)?;
        }
    }
    Ok(respond(SessionHoldReply::new(state, waiting)))
}

pub(super) fn start_error() -> RunError {
    RunError::new(
        "permanent",
        "The model is no longer available",
        errors::MODEL_UNKNOWN,
    )
}

pub(super) fn held_awaits(world: &World, sess: &Sess) -> Option<RunAwaits> {
    let (hold, since_ms) = sess.turn_hold.as_ref().filter(|(hold, _)| hold.on)?;
    let mut wait = RunAwaits::session_hold(*since_ms, hold.reason.clone().map(RunReason::from));
    if world.serves(groups::CAUSES) {
        wait.causes =
            Some(json!([{"code": "chat_on_hold", "group": "wait", "module": "llm-runner"}]));
    }
    Some(wait)
}

pub(super) fn queued_answer(world: &World, sess: &Sess, queued: &Queued) -> Option<Reply> {
    if queued.state == "pending" {
        if let Some(wait) = held_awaits(world, sess) {
            return Some(respond(
                SendReply::new(send_states::PENDING)
                    .with_submission_id(&queued.send_id)
                    .with_send_awaits(wait),
            ));
        }
    }
    let delivery = queued.delivery.as_ref()?;
    let run = sess.run(&delivery.run_id)?;
    if run.state == "error"
        && run.usage.steps == 0
        && run
            .error
            .as_ref()
            .and_then(|error| error["provider_code"].as_str())
            == Some(errors::MODEL_UNKNOWN)
        && world.defects.session_hold != Some("start_reply_finished")
    {
        return Some(respond(
            SendReply::new(send_states::NOT_DELIVERED)
                .with_run_id(&delivery.run_id)
                .with_reason(REASON_START_REFUSED),
        ));
    }
    None
}
