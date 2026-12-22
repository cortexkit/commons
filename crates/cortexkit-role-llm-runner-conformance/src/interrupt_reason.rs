//! An unanswered dispatch seals an interrupted run; a drained call lets it continue (§6.5).

use crate::{
    drive::{
        call, decode, expect_ok, head, run_result, send_params, send_status, wait_run_end,
        wait_send_run, Mint, MAX_POLLS,
    },
    route::RunnerRoute,
    subject::{Capability, LlmRunnerSubject, Script, ScriptedPart, ScriptedTurn},
};
use cortexkit_role_llm_runner::{
    awaits::RunAwaits,
    capabilities as groups, ops,
    run::{interrupt_reasons, RunReason, RunState, RunStatus},
    send::SendReply,
};
use serde_json::json;
use std::{collections::BTreeSet, path::Path};

#[derive(Clone, Copy)]
pub enum Drain {
    Zero,
    Ordinary,
}

fn check_send_awaits(operation: &str, reply: &SendReply, run_started: bool) -> Result<(), String> {
    let Some(wait) = &reply.send_awaits else {
        return Ok(());
    };
    if !wait.well_formed() {
        return Err(format!("{operation} returned malformed send_awaits"));
    }
    if wait.reason == Some(RunReason::RunnerRestart)
        && !wait
            .deadline_ms
            .is_some_and(|deadline| *wait == RunAwaits::runner_restart(wait.since_ms, deadline))
    {
        return Err(format!(
            "{operation} send_awaits with reason runner_restart must have party runner, since_ms and deadline_ms, with no next_ms or other wait fields"
        ));
    }
    if wait.reason == Some(RunReason::CredentialVaultUnavailable)
        && *wait != RunAwaits::credential_vault_unavailable(wait.since_ms)
    {
        return Err(format!(
            "{operation} send_awaits with reason credential_vault_unavailable must have party runner, since_ms and a deadline_ms five minutes later, with no next_ms or other wait fields"
        ));
    }
    if run_started {
        return Err(format!(
            "{operation} still reports send_awaits after the send's run started"
        ));
    }
    Ok(())
}

async fn find_started_run<S: LlmRunnerSubject>(
    subject: &S,
    route: &S::Route,
    declared: &BTreeSet<Capability>,
    send_id: &str,
    reply: &SendReply,
) -> Result<String, String>
where
    S::Route: RunnerRoute,
{
    if !declared.contains(&Capability::SendStatus) {
        return wait_send_run(subject, route, declared, send_id, reply).await;
    }
    // The held tool call proves the run started. Read status even if the
    // first reply already named the run: that id does not show the wait cleared.
    for _ in 0..MAX_POLLS {
        let status = send_status(route, send_id).await?;
        check_send_awaits("session.send_status", &status, true)?;
        if let Some(run_id) = reply.run_id.as_ref().or(status.run_id.as_ref()) {
            return Ok(run_id.clone());
        }
        subject.pause().await;
    }
    Err(format!(
        "no run found for send {send_id} within {MAX_POLLS} polls"
    ))
}

pub async fn shutdown<S: LlmRunnerSubject>(
    subject: &S,
    work_dir: &Path,
    declared: &BTreeSet<Capability>,
    mint: &Mint,
    drain: Drain,
) -> Result<(), String>
where
    S::Route: RunnerRoute,
{
    let root = work_dir.join(match drain {
        Drain::Zero => "interrupt-reason-shutdown",
        Drain::Ordinary => "restart-resumes-drained-call",
    });
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let handle = subject.spawn(&root).await.map_err(|e| e.to_string())?;
    let session = mint.next("shutdown-session");
    let mut held = mint.call("shutdown-held");
    held.hold = true;
    let (final_part, final_text) = mint.text("continued after drain");
    subject
        .install_script(
            &session,
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![ScriptedPart::ToolCall(held.clone())]),
                    ScriptedTurn::new(vec![final_part]),
                ],
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    let route = subject
        .session_route(&handle, &session, &subject.owner_stamp())
        .await
        .map_err(|e| e.to_string())?;
    if matches!(drain, Drain::Zero) {
        crate::send_helpers::require_declared(&route, groups::INTERRUPT_REASON, ops::RUN_RESULT)
            .await?;
    }
    let send_id = mint.next("shutdown-send");
    let params = send_params(subject, &session, true, "shutdown probe", &send_id, None);
    let reply: SendReply = decode(
        "session.send",
        expect_ok(
            "session.send",
            call(&route, ops::SESSION_SEND, params).await?,
        )?,
    )?;
    check_send_awaits("session.send", &reply, false)?;
    subject
        .await_tool_call(&held.arguments)
        .await
        .map_err(|e| e.to_string())?;
    let run = find_started_run(subject, &route, declared, &send_id, &reply).await?;
    if run_result(&route, &run).await?.state != "active" {
        return Err("shutdown control run is not active".into());
    }
    drop(route);
    match drain {
        Drain::Zero => subject
            .stop_with_zero_drain(handle)
            .await
            .map_err(|e| e.to_string())?,
        // The ordinary harness stop gives the runner time to settle the held call.
        Drain::Ordinary => drop(handle),
    }
    let handle = subject.restart(&root).await.map_err(|e| e.to_string())?;
    let route = subject
        .session_route(&handle, &session, &subject.owner_stamp())
        .await
        .map_err(|e| e.to_string())?;
    if matches!(drain, Drain::Ordinary) {
        // Never release the provider's reply or re-send the prompt. Recovery
        // must continue the original run on the runner's recorded result.
        let reply = reply.with_run_id(&run);
        wait_run_end(subject, &route, declared, None, &reply).await?;
        let result = run_result(&route, &run).await?;
        if result.run_state() != RunState::Completed
            || result
                .final_message
                .as_ref()
                .map(|message| message.text.as_str())
                != Some(final_text.as_str())
        {
            return Err(format!(
                "the run with a drained tool call must continue to its scripted completion: {result:?}"
            ));
        }
        if subject.tool_invocations(&held.arguments).await != 1 {
            return Err("the drained tool call must not be re-dispatched".into());
        }
        return Ok(());
    }
    let result = run_result(&route, &run).await?;
    if result.state != "interrupted"
        || result.reason.as_deref() != Some(interrupt_reasons::RUNNER_SHUTDOWN)
    {
        return Err(format!(
            "planned stop must record interrupted reason runner_shutdown: {result:?}"
        ));
    }
    let last = head(&route)
        .await?
        .last_run_state
        .ok_or("missing last_run_state after shutdown")?;
    if last.run_id != run || last.reason != result.reason {
        return Err(format!(
            "last_run_state disagrees with durable reason: {last:?}"
        ));
    }
    if declared.contains(&Capability::RunStatus) {
        let status: RunStatus = decode(
            "run.status",
            expect_ok(
                "run.status",
                call(&route, ops::RUN_STATUS, json!({"run_id":run})).await?,
            )?,
        )?;
        if status.state != result.state || status.reason.map(String::from) != result.reason {
            return Err("run.status disagrees with durable shutdown reason".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cortexkit_role_llm_runner::send::states;

    #[test]
    fn a_vault_wait_must_end_five_minutes_after_its_first_failure() {
        let reply = |wait| SendReply::new(states::PENDING).with_send_awaits(wait);
        let wait = RunAwaits::credential_vault_unavailable(1_000);
        assert_eq!(wait.deadline_ms, Some(301_000));
        check_send_awaits("session.send", &reply(wait.clone()), false).unwrap();

        let mut moved = wait.clone();
        moved.deadline_ms = Some(361_000);
        let mut timed = wait;
        timed.next_ms = Some(2_000);
        for wrong in [moved, timed] {
            let error = check_send_awaits("session.send", &reply(wrong), false).unwrap_err();
            assert!(error.contains("credential_vault_unavailable"), "{error}");
        }
    }
}
