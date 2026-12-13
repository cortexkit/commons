//! `run_usage` cases, run only when the subject declares `run_usage`: a
//! run's token usage on `run.result` and `run.status` (contract §6.4).

use cortexkit_role_llm_runner::{
    capabilities as groups, ops,
    run::{RunStatus, RunUsage},
    send::SendReply,
};
use serde_json::json;

use crate::{
    cases::{Case, Ending},
    drive::{call, decode, expect_ok, run_result, send_params, wait_run_end},
    route::RunnerRoute,
    subject::{Capability, LlmRunnerSubject, Script, ScriptedPart, ScriptedTurn, ScriptedUsage},
};

type Check = Result<(), String>;

pub async fn run<S>(case: &Case<'_, S>, name: &str) -> Check
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    match name {
        "run_usage_counts_reported_steps" => counts_reported_steps(case).await,
        other => Err(format!("unknown run_usage case {other}")),
    }
}

pub(crate) async fn stopped_step<S: LlmRunnerSubject>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let Some((session, result)) = crate::cancel::stop_streaming_step(case).await? else {
        return Ok(Ending::Inapplicable(crate::cancel::NO_HELD_STREAM.into()));
    };
    let usage = result
        .usage
        .as_ref()
        .ok_or("run.result omitted usage for the stopped step")?;
    if usage.steps != 0
        || usage.unreported_steps != 0
        || usage.stopped_steps != Some(1)
        || !usage.output_tokens.is_some_and(|tokens| tokens > 0)
        || !usage
            .estimated
            .as_ref()
            .is_some_and(|names| names.iter().any(|name| name == "output_tokens"))
        || !usage.consistent()
    {
        return Err(format!("run.result usage is not consistent with one stopped step and estimated output: {usage:?}"));
    }
    if case.declared.contains(&Capability::RunStatus) {
        let status: RunStatus = decode(
            "run.status",
            expect_ok(
                "run.status",
                call(
                    &session.route,
                    ops::RUN_STATUS,
                    json!({"run_id": result.run_id}),
                )
                .await?,
            )?,
        )?;
        if status.usage.as_ref() != Some(usage) {
            return Err(format!(
                "run.status stopped-step usage {:?} differs from run.result: {usage:?}",
                status.usage
            ));
        }
    }
    Ok(Ending::Passed)
}

/// The five totals of `usage`, named, in wire order.
fn totals(usage: &RunUsage) -> [(&'static str, Option<u64>); 5] {
    [
        ("input_tokens", usage.input_tokens),
        ("cached_input_tokens", usage.cached_input_tokens),
        ("cache_write_tokens", usage.cache_write_tokens),
        ("output_tokens", usage.output_tokens),
        ("reasoning_tokens", usage.reasoning_tokens),
    ]
}

/// What the run's `usage` must say after the two scripted steps: both
/// reported, each total the sum over the steps that reported it, and
/// `reasoning_tokens` absent when no step reported any.
fn check_usage(what: &str, usage: &RunUsage, steps: &[ScriptedUsage]) -> Check {
    let sum = |field: fn(&ScriptedUsage) -> u64| Some(steps.iter().map(field).sum::<u64>());
    let reasoning = steps
        .iter()
        .filter_map(|s| s.reasoning_tokens)
        .reduce(|total, tokens| total + tokens);
    let expected = [
        ("input_tokens", sum(|s| s.input_tokens)),
        ("cached_input_tokens", sum(|s| s.cache_read_tokens)),
        ("cache_write_tokens", sum(|s| s.cache_write_tokens)),
        ("output_tokens", sum(|s| s.output_tokens)),
        ("reasoning_tokens", reasoning),
    ];
    if usage.steps != steps.len() as u64 || usage.unreported_steps != 0 {
        return Err(format!(
            "{what} usage counts {} steps with {} unreported, but the run completed {} steps \
             and the scripted model reported usage for every one: {usage:?}",
            usage.steps,
            usage.unreported_steps,
            steps.len()
        ));
    }
    for ((name, got), (_, want)) in totals(usage).into_iter().zip(expected) {
        if let (Some(seen), Some(output)) = (got, usage.output_tokens) {
            if name == "reasoning_tokens" && seen > output {
                return Err(format!(
                    "{what} usage reports reasoning_tokens {seen} and output_tokens {output}: \
                     reasoning is a breakdown of output, never an addition to it, so it can \
                     never exceed output_tokens"
                ));
            }
        }
        match (got, want) {
            (Some(0), None) => {
                return Err(format!(
                    "{what} usage reports {name} as 0, but the scripted model reported no \
                     {name} for any step: a total no step reported must be absent, never 0"
                ))
            }
            (got, want) if got != want => {
                return Err(format!(
                    "{what} usage reports {name} {got:?}, but the scripted model reported \
                     {want:?} over the run's steps"
                ))
            }
            _ => {}
        }
    }
    if usage.by_model.is_empty() || !usage.consistent() {
        return Err(format!(
            "{what} usage has inconsistent counts, by_model totals or cache-write split \
             (one entry per provider, model and variant, each with a step; any split \
             must carry both lifetimes summing to cache_write_tokens): {usage:?}"
        ));
    }
    Ok(())
}

async fn counts_reported_steps<S>(case: &Case<'_, S>) -> Check
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    // Counts distinct per field and per step, so a total taken from one step
    // or from the wrong field differs from the sum.
    let plain = [
        ScriptedUsage::new(11, 101, 7, 13),
        ScriptedUsage::new(17, 211, 3, 19),
    ];
    measure(case, "run-usage", &plain).await?;
    // Only the second step reports reasoning, so the total must come from
    // that step alone, and it stays a breakdown of that step's output.
    let with_reasoning = [
        ScriptedUsage::new(11, 101, 7, 13),
        ScriptedUsage::new(17, 211, 3, 19).with_reasoning_tokens(7),
    ];
    measure(case, "run-usage", &with_reasoning).await
}

/// One scripted run of two steps, a tool call and then the final text, each
/// reporting `reported`'s usage, and the run's `usage` checked against it.
async fn measure<S>(case: &Case<'_, S>, label: &str, reported: &[ScriptedUsage; 2]) -> Check
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let tool_call = case.mint.call("usage-call");
    let (last, _) = case.mint.text("usage-final");
    let mut session = case
        .open(
            label,
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![ScriptedPart::ToolCall(tool_call)])
                        .with_usage(reported[0].clone()),
                    ScriptedTurn::new(vec![last]).with_usage(reported[1].clone()),
                ],
            },
        )
        .await?;
    crate::send_helpers::require_declared(&session.route, groups::RUN_USAGE, ops::RUN_RESULT)
        .await?;
    let prompt = case.mint.next("usage-prompt");
    let send_id = case.mint.next("usage-send");
    let reply: SendReply = decode(
        "session.send",
        expect_ok(
            "session.send",
            call(
                &session.route,
                ops::SESSION_SEND,
                send_params(case.subject, &session.name, true, &prompt, &send_id, None),
            )
            .await?,
        )?,
    )?;
    session.first = Some((send_id, prompt));
    let end = wait_run_end(case.subject, &session.route, case.declared, None, &reply).await?;
    let result = run_result(&session.route, &end.run_id).await?;
    let Some(usage) = &result.usage else {
        return Err(format!(
            "run.result of an ended run carries no usage, though the runner declares \
             run_usage: {result:?}"
        ));
    };
    check_usage("run.result", usage, reported)?;
    if case.declared.contains(&Capability::RunStatus) {
        // The ended run has completed steps, so run.status must carry usage
        // too. Before its first step completes, usage may be present or
        // absent, so the case does not read run.status then.
        let status: RunStatus = decode(
            "run.status",
            expect_ok(
                "run.status",
                call(
                    &session.route,
                    ops::RUN_STATUS,
                    json!({"run_id": end.run_id}),
                )
                .await?,
            )?,
        )?;
        if let Some(status_usage) = &status.usage {
            check_usage("run.status", status_usage, reported)?;
        }
        if status.usage.as_ref() != Some(usage) {
            return Err(format!(
                "run.status of the ended run carries usage {:?}, but run.result carries \
                 {usage:?}",
                status.usage
            ));
        }
    }
    Ok(())
}
