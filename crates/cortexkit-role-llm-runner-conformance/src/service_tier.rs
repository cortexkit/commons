//! Tier refusals, fixed run settings and truthful served-tier usage.

use cortexkit_role_llm_runner::{
    capabilities,
    describe::RoleDescribe,
    ops,
    run::RunState,
    send::{SendReply, SendState},
    service_tier::ServiceTier,
};
use serde_json::json;

use crate::{
    cases::{Case, Ending, Session},
    drive::{
        call, decode, expect_error, expect_ok, run_result, wait_run_end, wait_send_run,
        wait_send_run_after,
    },
    route::RunnerRoute,
    subject::{LlmRunnerSubject, Script, ScriptedPart, ScriptedTurn},
};

async fn send<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &mut Session<S::Route>,
    tier: ServiceTier,
) -> Result<(String, SendReply), String>
where
    S::Route: RunnerRoute,
{
    let id = case.mint.next("tier-send");
    let mut params = case.params(session, "answer briefly", &id, None);
    params["service_tier"] = json!(tier);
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
    delivery: Option<&str>,
    tier: &str,
    reason: &str,
) -> Result<(), String>
where
    S::Route: RunnerRoute,
{
    let mut params = case.params(
        session,
        "answer briefly",
        &case.mint.next("tier-refused"),
        delivery,
    );
    params["service_tier"] = json!(tier);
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
            case.subject
                .hold_next_model_step(&session.name)
                .await
                .map_err(|e| e.to_string())?;
            let can_steer = describe.declares(capabilities::STEER);
            let can_observe_tier = describe.declares(capabilities::RUN_USAGE);
            let held = async {
                let (id, reply) = send(case, &mut session, ServiceTier::Fast).await?;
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
                        Some("steer"),
                        ServiceTier::Standard.as_str(),
                        "run_tier_fixed",
                    )
                    .await
                    .map_err(|error| format!("tier steer: {error}"))?;
                }
                let (queued_id, queued) = send(case, &mut session, ServiceTier::Standard)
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
                let result = run_result(&session.route, run_id).await?;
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
            }
            let mut inapplicable = Vec::new();
            if !can_steer {
                inapplicable
                    .push("run_tier_fixed steer refusal: role.describe does not declare steer");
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
            let (_, reply) = send(case, &mut session, ServiceTier::Fast).await?;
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
