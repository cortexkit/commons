//! Adapter-side spending-limit fixture and defects for the `on_spend_limit` cases.

use super::*;
use cortexkit_role_llm_runner::send::OnSpendLimit;
use cortexkit_role_llm_runner_conformance::SpendLimitPoint;

#[derive(Clone, Debug)]
pub(super) struct ArmedLimit {
    pub point: SpendLimitPoint,
    pub limit: Value,
}

/// A defect applies only to sessions opened by the case named in the tuple.
/// Every `on_spend_limit` case opens its session with its own case name, so
/// the `cf-<case>-` prefix confines a defect to that one case.
pub(super) fn fault(world: &World, session: &str) -> Option<&'static str> {
    world
        .defects
        .on_spend_limit
        .and_then(|(case, fault)| session.starts_with(&format!("cf-{case}-")).then_some(fault))
}

pub(super) fn prepare(world: &World, session: &str, point: SpendLimitPoint, limit: &Value) {
    world.spend_limits.lock().unwrap().insert(
        session.to_owned(),
        ArmedLimit {
            point,
            limit: limit.clone(),
        },
    );
}

/// A runner that learns of the limit before answering `session.send` refuses
/// it with `spend_limit_reached` and the `budget/v1` detail, storing nothing.
pub(super) fn refuse_at_send(world: &World, session: &str, request: &SendRequest) -> Option<Reply> {
    if !world.serves(groups::ON_SPEND_LIMIT)
        || !world.spend_limit_refuse_at_send
        || request.on_spend_limit() != OnSpendLimit::Refuse
    {
        return None;
    }
    let limit = world
        .spend_limits
        .lock()
        .unwrap()
        .get(session)
        .and_then(|armed| {
            (armed.point == SpendLimitPoint::BeforeFirstStep).then(|| armed.limit.clone())
        })?;
    if fault(world, session) == Some("pauses") {
        return None;
    }
    let code = if fault(world, session) == Some("wrong_code") {
        "budget_exhausted"
    } else {
        errors::SPEND_LIMIT_REACHED
    };
    Some(refuse(code, Some(json!({"limit": limit}))))
}

/// Check an armed spending limit just before a model request would leave.
/// Returns true when the run left the active state (paused or ended `error`),
/// in which case `drive` stops without calling the model.
pub(super) fn before_model_step(
    module: &Module,
    session: &str,
    run_id: &str,
    turn_index: usize,
) -> Result<bool, Killed> {
    let limit = module
        .world
        .spend_limits
        .lock()
        .unwrap()
        .get(session)
        .and_then(|armed| {
            let first_limited_step = match armed.point {
                SpendLimitPoint::BeforeFirstStep => 0,
                SpendLimitPoint::AfterToolResults => 1,
            };
            (turn_index >= first_limited_step).then(|| armed.limit.clone())
        });
    let Some(limit) = limit else {
        return Ok(false);
    };
    let sess = module.sessions.lock().unwrap()[session].clone();
    let mode = sess
        .run(run_id)
        .map(|run| run.on_spend_limit)
        .unwrap_or_default();
    let fault = fault(&module.world, session);
    if (mode == OnSpendLimit::Refuse || fault == Some("treat_absent_as_refuse"))
        && fault != Some("pauses")
    {
        if fault == Some("extra_model_request") && turn_index >= 1 {
            // The runner sends one more request to the model after the
            // limit before reporting it: the model sees two requests.
            module.world.model_calls.lock().unwrap().insert((
                session.to_owned(),
                run_id.to_owned(),
                turn_index,
            ));
        }
        let mut error = json!({
            "class": "permanent",
            "message": "A person's spending limit was reached and the send asked not to wait.",
            "provider_code": errors::SPEND_LIMIT_REACHED,
            "detail": {"limit": limit}
        });
        if fault == Some("sets_cause") {
            error["cause"] = json!("spend_limit");
        }
        let mut record = json!({
            "kind": "terminal",
            "run_id": run_id,
            "state": "error",
            "error": error,
        });
        if turn_index == 0 {
            record["send_id"] = json!(sess
                .sends
                .iter()
                .find(|(_, send)| send.run_id == run_id)
                .map(|(id, _)| id.clone())
                .unwrap_or_default());
            record["not_delivered_reason"] = json!(if fault == Some("wrong_reason") {
                "routing_refused"
            } else {
                cortexkit_role_llm_runner::send::REASON_SPEND_LIMIT_REACHED
            });
        }
        module.commit(session, record)?;
        return Ok(true);
    }
    let mut record = json!({"kind": "spend_limit_pause", "run_id": run_id, "limit": limit});
    if session.starts_with("cf-spend_check_wait_keeps_limit_pause-") {
        record["card_id"] = json!("example-spending-card");
    }
    module.commit(session, record)?;
    Ok(true)
}
