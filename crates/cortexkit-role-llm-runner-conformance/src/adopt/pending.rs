use cortexkit_role_llm_runner::{baseline::Baseline, content_digest::content_digest, rungs};

use super::*;
use crate::{session_change, subject::RefreshVariant};

pub(super) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
) -> Result<Ending, String> {
    let describe = case.checked_describe().await?;
    for group in [groups::ADOPT, groups::SESSION_CHANGE] {
        if !describe.declares(group) {
            return Ok(Ending::Inapplicable(format!(
                "role.describe does not declare {group}"
            )));
        }
    }

    let (session, effective) = host_session(case, "adopt-pending", Script::default(), None).await?;
    let route = &session.route;
    adopt(route, &case.mint.next("bind-owner"), &effective).await?;
    let initial = session_change::baseline(route).await?;
    let Some(policy) = session_change::tool_rungs(&initial)?
        .into_iter()
        .find(|rung| rung == rungs::ON_PREFIX_REBUILD)
    else {
        return Ok(Ending::Inapplicable(
            "the session does not support on_prefix_rebuild for tools".into(),
        ));
    };
    let Some(accepted) =
        session_change::plan_for(case, &session.name, RefreshVariant::ChangedTools)
    else {
        return Ok(Ending::Inapplicable(
            "the adapter supplies no refresh plan with another tool set".into(),
        ));
    };
    let other = host_plan(case, &session.name, true)?;
    let effective_id = content_digest(&Value::Object(effective.clone()));
    let accepted_id = content_digest(&Value::Object(accepted.plan.clone()));
    let other_id = content_digest(&Value::Object(other.clone()));
    if effective_id == accepted_id || effective_id == other_id || accepted_id == other_id {
        return Ok(Ending::Inapplicable(
            "the adapter supplies fewer than three distinct host and refresh plan identities"
                .into(),
        ));
    }

    let (refresh, _) = session_change::accepted(route, &accepted.plan, &policy, 1).await?;
    let before = session_change::baseline(route).await?;
    if before.accepted_generation == refresh.accepted_generation
        && before.applied_generation == refresh.accepted_generation
        && before.pending.is_none()
    {
        return Ok(Ending::Inapplicable(
            "the refreshed plan was already applied before adoption could be checked".into(),
        ));
    }
    if before.pending.as_ref() != Some(&refresh.pending)
        || before.accepted_generation != refresh.accepted_generation
        || before.applied_generation != initial.applied_generation
    {
        return Err(format!(
            "session.baseline did not show the accepted refresh waiting: {before:?}"
        ));
    }
    let history = transcript(route).await?;

    let name = "session.adopt with the latest accepted plan";
    let send_id = case.mint.next("adopt-accepted");
    let first = expect_ok(name, adopt_raw(route, &send_id, &accepted.plan).await?)?;
    let reply = checked_adopt_reply(first.clone())?;
    expect_digest(name, &reply, &accepted_id)?;
    unchanged_state(route, &before, &history, name).await?;

    let name = "session.adopt with the effective plan";
    let reply = adopt(route, &case.mint.next("adopt-effective"), &effective).await?;
    expect_digest(name, &reply, &effective_id)?;
    unchanged_state(route, &before, &history, name).await?;

    let name = "session.adopt with a third plan";
    let error = expect_error(
        name,
        adopt_raw(route, &case.mint.next("adopt-other"), &other).await?,
    )?;
    expect_code(name, &error, errors::PLAN_DRIFT)?;
    let detail: PlanDriftDetail =
        decode("the plan_drift detail", error.detail.unwrap_or(Value::Null))?;
    if detail.frozen.as_deref() != Some(&accepted_id) || detail.sent != other_id {
        return Err(format!(
            "{name} reported {detail:?}: plan_drift must name the latest accepted plan as frozen \
             ({accepted_id}) and the third plan as sent ({other_id})"
        ));
    }

    let name = "an exact repeat of session.adopt with the latest accepted plan";
    let again = expect_ok(name, adopt_raw(route, &send_id, &accepted.plan).await?)?;
    if again != first {
        return Err(format!("{name} answered {again}, not the original {first}"));
    }
    unchanged_state(route, &before, &history, name).await?;
    Ok(Ending::Passed)
}

fn expect_digest(what: &str, reply: &AdoptReply, expected: &str) -> Check {
    if reply.applied_plan_digest != expected {
        return Err(format!(
            "{what} answered applied_plan_digest {}, expected {expected}",
            reply.applied_plan_digest
        ));
    }
    Ok(())
}

async fn unchanged_state<R: RunnerRoute>(
    route: &R,
    before: &Baseline,
    history: &Transcript,
    what: &str,
) -> Check {
    let after = session_change::baseline(route).await?;
    if after != *before {
        return Err(format!(
            "{what} changed session.baseline: expected applied_generation {} and pending {:?}, \
             got applied_generation {} and pending {:?}; before {before:?}, after {after:?}",
            before.applied_generation, before.pending, after.applied_generation, after.pending
        ));
    }
    unchanged(route, history, what).await
}
