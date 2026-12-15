//! Admission, next-run visibility and model isolation for the plan's display word.

use cortexkit_role_llm_runner::{
    baseline::BaselineReply,
    errors, ops,
    plan_view::PlanView,
    rungs,
    send::SendReply,
    session_change::RefreshReply,
    turn_end_word::{PLAN_TURN_END_WORD, PLAN_TURN_END_WORD_FIELD},
};
use serde_json::{json, Value};

use crate::{
    cases::{Case, Ending, Session},
    drive::{call, decode, expect_code, expect_error, expect_ok, wait_run_end},
    route::RunnerRoute,
    session_change::{refresh, run_once},
    subject::{LlmRunnerSubject, Script, ScriptedPart, ScriptedTurn},
};

const PROMPT: &str = "Answer the question";

pub(crate) async fn run<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    match name {
        "turn_end_word_undeclared_refused" => refused(case, &[("undeclared", "sent")]).await,
        "turn_end_word_invalid_refused" => {
            refused(
                case,
                &[
                    ("empty", ""),
                    ("trailing space", "sent "),
                    ("33 bytes", "123456789012345678901234567890123"),
                    ("newline", "se\nnt"),
                ],
            )
            .await
        }
        "turn_end_word_applies_next_run" => next_run(case).await,
        "turn_end_word_not_model_input" => model_input(case).await,
        _ => Err(format!("unknown turn_end_word case {name}")),
    }
}

fn script(turns: usize) -> Script {
    Script {
        turns: (0..turns)
            .map(|_| ScriptedTurn::new(vec![ScriptedPart::Text("ordinary answer".into())]))
            .collect(),
    }
}

async fn refused<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    words: &[(&str, &str)],
) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    for (name, word) in words {
        let session = case.open("turn-end-word-refused", script(1)).await?;
        let id = case.mint.next("turn-end-word-send");
        let mut params = case.params(&session, PROMPT, &id, None);
        let Some(plan) = params.get_mut("plan").and_then(Value::as_object_mut) else {
            return Ok(no_plan());
        };
        plan.insert(PLAN_TURN_END_WORD.into(), json!(word));
        let label = format!("session.send with {name} turn_end_word");
        let error = expect_error(
            &label,
            call(&session.route, ops::SESSION_SEND, params).await?,
        )?;
        expect_code(&label, &error, errors::INVALID_PARAMS)?;
        if error.detail.as_ref().and_then(|d| d["field"].as_str()) != Some(PLAN_TURN_END_WORD_FIELD)
        {
            return Err(format!(
                "{label}: expected field {PLAN_TURN_END_WORD_FIELD}, got {:?}",
                error.detail
            ));
        }
        let baseline: BaselineReply = decode(
            "refused send baseline",
            expect_ok(
                "refused send baseline",
                call(&session.route, ops::SESSION_BASELINE, json!({})).await?,
            )?,
        )?;
        if baseline != BaselineReply::not_yet() {
            return Err(format!(
                "{label}: refused send admitted the session: {baseline:?}"
            ));
        }
    }
    Ok(Ending::Passed)
}

fn no_plan() -> Ending {
    Ending::Inapplicable("adapter supplies no admission plan".into())
}

async fn open_run<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &mut Session<S::Route>,
    id: String,
    params: Value,
) -> Result<String, String>
where
    S::Route: RunnerRoute,
{
    let reply: SendReply = decode(
        "creating send",
        expect_ok(
            "creating send",
            call(&session.route, ops::SESSION_SEND, params).await?,
        )?,
    )?;
    session.first = Some((id, PROMPT.into()));
    Ok(
        wait_run_end(case.subject, &session.route, case.declared, None, &reply)
            .await?
            .run_id,
    )
}

async fn view<R: RunnerRoute>(route: &R) -> Result<PlanView, String> {
    let reply = call(route, ops::SESSION_PLAN_VIEW, json!({})).await?;
    decode("session.plan_view", expect_ok("session.plan_view", reply)?)
}

async fn next_run<S: LlmRunnerSubject>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let mut session = case.open("turn-end-word-change", script(2)).await?;
    let id = case.mint.next("turn-end-word-send");
    let params = case.params(&session, PROMPT, &id, None);
    let Some(mut changed) = params["plan"].as_object().cloned() else {
        return Ok(no_plan());
    };
    let first_run = open_run(case, &mut session, id, params).await?;
    let before = view(&session.route).await?;
    if before.turn_end_word.is_some() {
        return Err("initial plan_view served a word absent from the plan".into());
    }
    let generation = before.generation + 1;
    // Change only display metadata, not the fetched system text or tools.
    changed.insert(PLAN_TURN_END_WORD.into(), json!("sent"));
    let answer: RefreshReply = decode(
        "turn_end_word refresh",
        expect_ok(
            "turn_end_word refresh",
            refresh(&session.route, &changed, rungs::IMMEDIATELY, generation).await?,
        )?,
    )?;
    if answer.accepted_generation != generation {
        return Err(format!(
            "refresh did not accept generation {generation}: {answer:?}"
        ));
    }
    let pending = view(&session.route).await?;
    if pending.generation != before.generation
        || pending.pending.as_ref().map(|plan| plan.generation) != Some(generation)
        || pending.turn_end_word.is_some()
    {
        return Err("plan_view must keep the original generation and omit the pending word before the next run".into());
    }

    changed.insert(PLAN_TURN_END_WORD.into(), json!("different"));
    let label = "same generation with a different turn_end_word";
    let error = expect_error(
        label,
        refresh(&session.route, &changed, rungs::IMMEDIATELY, generation).await?,
    )?;
    expect_code(label, &error, errors::GENERATION_STALE)?;

    run_once(case, &mut session, Some(&first_run)).await?;
    let applied = view(&session.route).await?;
    if applied.generation != generation
        || applied.pending.is_some()
        || applied.turn_end_word.as_deref() != Some("sent")
    {
        return Err(
            "plan_view must serve the applied generation and its word after the next run".into(),
        );
    }
    Ok(Ending::Passed)
}

async fn model_input<S: LlmRunnerSubject>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    // Deliberately absent from fixture guidance: any occurrence at model
    // ingress shows the runner forwarded display metadata, not fetched text.
    const MARKER: &str = "fixture-end-word-72c1";
    let mut session = case.open("turn-end-word-ingress", script(1)).await?;
    let id = case.mint.next("turn-end-word-send");
    let mut params = case.params(&session, PROMPT, &id, None);
    let Some(plan) = params.get_mut("plan").and_then(Value::as_object_mut) else {
        return Ok(no_plan());
    };
    plan.insert(PLAN_TURN_END_WORD.into(), json!(MARKER));
    open_run(case, &mut session, id, params).await?;
    if view(&session.route).await?.turn_end_word.as_deref() != Some(MARKER) {
        return Err("plan_view did not serve the creating plan's turn_end_word".into());
    }
    let requests = match case.subject.raw_model_requests(&session.name).await {
        Ok(requests) => requests,
        Err(error) => {
            return Ok(Ending::Inapplicable(format!(
                "adapter cannot supply raw model requests: {error}"
            )))
        }
    };
    if requests.is_empty() {
        return Err("raw model capture recorded no requests after a completed run".into());
    }
    for (index, request) in requests.iter().enumerate() {
        let body: Value = serde_json::from_slice(&request.body)
            .map_err(|error| format!("model request {index} is not JSON: {error}"))?;
        if body.to_string().contains(MARKER) {
            return Err(format!("turn_end_word reached model request {index}"));
        }
    }
    Ok(Ending::Passed)
}
