//! Tier refusals, fixed run settings and truthful served-tier usage.

use cortexkit_role_llm_runner::{
    capabilities,
    delivery_order::Mode,
    describe::RoleDescribe,
    ops,
    run::RunState,
    send::{SendReply, SendState, DELIVERY_FIELD},
    service_tier::ServiceTier,
};
use serde_json::{json, Value};

use crate::{
    cases::{Case, Ending, Session},
    drive::{
        call, decode, expect_error, expect_ok, run_result, wait_run_end, wait_send_run,
        wait_send_run_after,
    },
    route::RunnerRoute,
    subject::{LlmRunnerSubject, Script, ScriptedPart, ScriptedTurn},
};

const STEER_OR_IDLE: [Mode; 2] = [Mode::Steer, Mode::IdleStart];

fn tier_params<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    id: &str,
    delivery: Option<Value>,
    tier: &str,
) -> Value
where
    S::Route: RunnerRoute,
{
    let mut params = case.params(session, "answer briefly", id, None);
    if let Some(delivery) = delivery {
        params[DELIVERY_FIELD] = delivery;
    }
    params["service_tier"] = json!(tier);
    params
}

async fn send<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &mut Session<S::Route>,
    delivery: Option<Value>,
    tier: ServiceTier,
) -> Result<(String, SendReply), String>
where
    S::Route: RunnerRoute,
{
    let id = case.mint.next("tier-send");
    let params = tier_params(case, session, &id, delivery, tier.as_str());
    let reply = decode(
        "tier send",
        expect_ok(
            "tier send",
            call(&session.route, ops::SESSION_SEND, params).await?,
        )?,
    )?;
    session
        .first
        .get_or_insert_with(|| (id.clone(), "answer briefly".into()));
    Ok((id, reply))
}

async fn refusal<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    delivery: Option<Value>,
    tier: &str,
    reason: &str,
) -> Result<(), String>
where
    S::Route: RunnerRoute,
{
    let params = tier_params(
        case,
        session,
        &case.mint.next("tier-refused"),
        delivery,
        tier,
    );
    let error = expect_error(
        "tier send",
        call(&session.route, ops::SESSION_SEND, params).await?,
    )?;
    if error.code != "invalid_params"
        || error.detail != Some(json!({"field":"service_tier","reason":reason}))
    {
        return Err(format!(
            "expected invalid_params service_tier {reason}, got {error:?}"
        ));
    }
    Ok(())
}

async fn completed_at_tier<R: RunnerRoute>(
    route: &R,
    run_id: &str,
    tier: ServiceTier,
    can_observe_tier: bool,
) -> Result<(), String> {
    let result = run_result(route, run_id).await?;
    if result.run_state() != RunState::Completed {
        return Err(format!("{tier:?} run did not complete: {result:?}"));
    }
    if can_observe_tier {
        let usage = result
            .usage
            .ok_or_else(|| format!("{tier:?} run omitted usage"))?;
        let applied = (!tier.is_standard()).then_some(tier.as_str());
        if usage.service_tier_applied.as_deref() != applied {
            return Err(format!("run did not apply {tier:?}: {usage:?}"));
        }
    }
    Ok(())
}

pub async fn run<S: LlmRunnerSubject>(case: &Case<'_, S>, name: &str) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let mut session = case
        .open(
            "service-tier",
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![ScriptedPart::Text("first".into())]),
                    ScriptedTurn::new(vec![ScriptedPart::Text("second".into())]),
                    ScriptedTurn::new(vec![ScriptedPart::Text("third".into())]),
                    ScriptedTurn::new(vec![ScriptedPart::Text("fourth".into())]),
                ],
            },
        )
        .await?;
    let describe: RoleDescribe = decode(
        "role.describe",
        expect_ok(
            "role.describe",
            call(&session.route, ops::ROLE_DESCRIBE, json!({})).await?,
        )?,
    )?;
    if !describe.declares(capabilities::SERVICE_TIER) {
        return Ok(Ending::Inapplicable(
            "role.describe does not declare service_tier".into(),
        ));
    }
    if !case
        .subject
        .configure_service_tier(&session.name, name)
        .await
        .map_err(|e| e.to_string())?
    {
        return Ok(Ending::Inapplicable(
            "configure_service_tier cannot script this tier fixture".into(),
        ));
    }
    match name {
        "service_tier_unsupported_before_model" => {
            let before = case
                .subject
                .model_invocations(&session.name)
                .await
                .map_err(|e| e.to_string())?;
            for tier in [ServiceTier::Ultrafast.as_str(), "future-tier"] {
                refusal(case, &session, None, tier, "unsupported_tier").await?;
            }
            let after = case
                .subject
                .model_invocations(&session.name)
                .await
                .map_err(|e| e.to_string())?;
            if before != 0 || after != before {
                return Err(format!(
                    "unsupported tier reached model: {before} -> {after} calls"
                ));
            }
        }
        "service_tier_run_fixed" => {
            let can_steer = describe.declares(capabilities::STEER);
            let can_observe_tier = describe.declares(capabilities::RUN_USAGE);
            let list_inapplicable = if !describe.declares(capabilities::DELIVERY_ORDER) {
                Some("list-form tier checks: role.describe does not declare delivery_order")
            } else if !STEER_OR_IDLE
                .iter()
                .all(|mode| mode.is_declared_by(&describe))
            {
                Some("list-form tier checks: role.describe does not declare both steer and idle_start list modes")
            } else {
                None
            };
            let can_send_list = can_steer && list_inapplicable.is_none();
            case.subject
                .hold_next_model_step(&session.name)
                .await
                .map_err(|e| e.to_string())?;
            let held = async {
                let (id, reply) = send(case, &mut session, None, ServiceTier::Fast).await?;
                case.subject
                    .await_model_step(&session.name)
                    .await
                    .map_err(|e| e.to_string())?;
                // Once the hold is released, session.head may already point
                // at the queued run, so find the opening run while held.
                let fast_run =
                    wait_send_run(case.subject, &session.route, case.declared, &id, &reply).await?;
                if can_steer {
                    refusal(
                        case,
                        &session,
                        Some(json!("steer")),
                        ServiceTier::Standard.as_str(),
                        "run_tier_fixed",
                    )
                    .await
                    .map_err(|error| format!("tier steer: {error}"))?;
                }
                if can_send_list {
                    refusal(
                        case,
                        &session,
                        Some(json!(STEER_OR_IDLE)),
                        ServiceTier::Standard.as_str(),
                        "run_tier_fixed",
                    )
                    .await
                    .map_err(|error| format!("list-form tier steer: {error}"))?;
                }
                let (queued_id, queued) = send(case, &mut session, None, ServiceTier::Standard)
                    .await
                    .map_err(|error| format!("queued standard tier: {error}"))?;
                if SendState::parse(&queued.state) != SendState::Pending {
                    return Err(format!(
                        "standard send did not stay queued behind the held fast run: {queued:?}"
                    ));
                }
                Ok((fast_run, queued_id, queued))
            }
            .await;
            let released = case
                .subject
                .release_model_step(&session.name)
                .await
                .map_err(|e| e.to_string());
            let (fast_run, queued_id, queued) = held?;
            released?;
            let queued_run = wait_send_run_after(
                case.subject,
                &session.route,
                case.declared,
                &queued_id,
                &queued,
                Some(&fast_run),
            )
            .await?;
            if queued_run == fast_run {
                return Err(
                    "standard send joined the held fast run instead of starting its own".into(),
                );
            }
            let queued = queued.with_run_id(queued_run);
            let end = wait_run_end(
                case.subject,
                &session.route,
                case.declared,
                Some(&fast_run),
                &queued,
            )
            .await?;
            for (run_id, tier) in [
                (&fast_run, ServiceTier::Fast),
                (&end.run_id, ServiceTier::Standard),
            ] {
                completed_at_tier(&session.route, run_id, tier, can_observe_tier).await?;
            }
            if can_send_list {
                // Hold the list-started run so the matching-tier send sees an
                // active turn, without letting it race the standard queue probe.
                case.subject
                    .hold_next_model_step(&session.name)
                    .await
                    .map_err(|e| e.to_string())?;
                let held = async {
                    // Fast differs from the preceding standard run and the default.
                    let (id, reply) = send(
                        case,
                        &mut session,
                        Some(json!(STEER_OR_IDLE)),
                        ServiceTier::Fast,
                    )
                    .await
                    .map_err(|error| format!("list-form idle start: {error}"))?;
                    case.subject
                        .await_model_step(&session.name)
                        .await
                        .map_err(|e| format!("list-form idle start did not reach the model: {e}"))?;
                    let idle_run = wait_send_run_after(
                        case.subject,
                        &session.route,
                        case.declared,
                        &id,
                        &reply,
                        Some(&end.run_id),
                    )
                    .await?;
                    if idle_run == end.run_id || idle_run == fast_run {
                        return Err("list-form idle start did not start a new run".to_owned());
                    }
                    let (_, reply) = send(
                        case,
                        &mut session,
                        Some(json!(STEER_OR_IDLE)),
                        ServiceTier::Fast,
                    )
                    .await
                    .map_err(|error| format!("same-tier list-form steer: {error}"))?;
                    // An accepted list can stay pending until a new model request.
                    if !matches!(
                        reply.send_state(),
                        SendState::Pending | SendState::Active | SendState::Finished
                    ) || reply.run_id.as_ref().is_some_and(|id| id != &idle_run)
                    {
                        return Err(format!(
                            "same-tier list-form steer was not accepted into the held fast run: {reply:?}"
                        ));
                    }
                    Ok(idle_run)
                }
                .await;
                let released = case.subject.release_model_step(&session.name).await;
                let idle_run = held?;
                released.map_err(|e| e.to_string())?;
                case.settle_unread(&session.route, &idle_run).await?;
                completed_at_tier(
                    &session.route,
                    &idle_run,
                    ServiceTier::Fast,
                    can_observe_tier,
                )
                .await
                .map_err(|error| format!("list-form idle start: {error}"))?;
            }
            let mut inapplicable = Vec::new();
            if !can_steer {
                inapplicable
                    .push("run_tier_fixed steer refusal: role.describe does not declare steer");
            } else if let Some(reason) = list_inapplicable {
                inapplicable.push(reason);
            }
            if !can_observe_tier {
                inapplicable
                    .push("applied tier observation: role.describe does not declare run_usage");
            }
            if !inapplicable.is_empty() {
                return Ok(Ending::PassedWithInapplicableRule(inapplicable.join("; ")));
            }
        }
        "service_tier_unknown_never_echoed" => {
            let (_, reply) = send(case, &mut session, None, ServiceTier::Fast).await?;
            let end =
                wait_run_end(case.subject, &session.route, case.declared, None, &reply).await?;
            let result = run_result(&session.route, &end.run_id).await?;
            let usage = result.usage.ok_or("fast run omitted usage")?;
            if usage.service_tier_applied.as_deref() != Some(ServiceTier::Fast.as_str())
                || usage.service_tier_served.is_some()
            {
                return Err(format!(
                    "unknown wire must report applied fast and no served tier: {usage:?}"
                ));
            }
        }
        _ => return Err(format!("unknown service-tier case {name}")),
    }
    Ok(Ending::Passed)
}
