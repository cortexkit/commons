//! The crash cases: kill the runner at one of the role's points, restart it
//! on the same root, and check what the role's crash guarantees
//! (`CONTRACT.md` §14 in `cortexkit-role-llm-runner`) promise for that
//! point: ids and keys are never reused or changed, a run gets one terminal
//! state and a cut run is never `cancelled`, a tool call is dispatched at
//! most once, and a retried send writes nothing twice.
//!
//! Each point is cut once per run, on its own root, in one scenario. Two
//! sessions run on the root: session A runs to its end and is read before
//! the kill, so its pages can be compared after the restart; session B's
//! first send is the trigger the kill cuts. After the restart the suite
//! waits for B's durable send to end without a retry, then retries it with
//! the same `send_id` and checks what was recorded. At `Admitted` the send
//! was not yet durable, so the retry starts the run.

use std::{collections::BTreeSet, path::Path};

use cortexkit_role_harness::{CrashDriver, KillPoint, Trigger};
use cortexkit_role_llm_runner::{
    errors::tool_result_reasons,
    ops, points,
    read::{HeadMeta, ReadMessage},
    run::{interrupt_reasons, RunResult, RunState},
    send::SendReply,
};

use crate::{
    cases::entries_for,
    drive::{
        call, check_unique, decode, expect_ok, head, holding, prepare_send, read_all, request,
        result_marker, run_result, send_params, wait_run_end, Mint, MAX_POLLS,
    },
    route::RunnerRoute,
    subject::{Capability, LlmRunnerSubject, Script, ScriptedPart, ScriptedToolCall, ScriptedTurn},
};

/// The run-ops case that has no scenario of its own: it reads `run.result`
/// of the run the `DispatchIntent` kill cut, because a run can cut each
/// point only once.
const INTERRUPTED_CASE: &str = "run_result_interrupted_not_cancelled";

/// What one crash scenario observed.
pub struct CrashObservation {
    history_version_before_b: Option<u64>,
    /// Session A's transcript before the kill, and after the restart.
    before_a: Vec<ReadMessage>,
    after_a: Vec<ReadMessage>,
    /// Session B's transcript and head after the restart, once its run ended.
    after_b: Vec<ReadMessage>,
    head_b: HeadMeta,
    /// The reply to B's first send, retried after the restart.
    retry: SendReply,
    /// How often the tool provider ran B's call by the kill, and in all.
    invocations_at_kill: usize,
    invocations_after: usize,
    /// B's run, when the subject declares `run_ops`.
    run_result: Option<RunResult>,
    /// B's prompt, the text of its first step, its call, and the text of
    /// its final step.
    prompt: String,
    step_text: String,
    call: ScriptedToolCall,
    final_text: String,
    /// At `StepRecorded`, the earlier run's messages must survive unchanged.
    before_b: Vec<ReadMessage>,
}

/// The kill point a case's scenario cuts at, if it is a crash case.
pub fn point_of(case: &str) -> Option<&'static str> {
    if case == INTERRUPTED_CASE {
        return Some(points::DISPATCH_INTENT);
    }
    let name = case.strip_prefix("crash_at_")?;
    points::ALL.iter().copied().find(|point| *point == name)
}

fn turn(parts: Vec<ScriptedPart>) -> ScriptedTurn {
    ScriptedTurn::new(parts)
}

/// Run the scenario for `point` on a fresh root.
pub async fn observe<S>(
    subject: &S,
    driver: &mut CrashDriver<'_, S>,
    work_dir: &Path,
    declared: &BTreeSet<Capability>,
    mint: &Mint,
    point: &'static str,
) -> Result<CrashObservation, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let root = work_dir.join(format!("crash-{point}"));
    std::fs::create_dir_all(&root).map_err(|e| format!("creating {}: {e}", root.display()))?;
    let owner = subject.owner_stamp();
    let install = |name: String, script: Script| async move {
        subject
            .install_script(&name, script)
            .await
            .map_err(|e| format!("installing the script of {name}: {e}"))
    };

    let name_a = mint.next(&format!("crash-{point}-a"));
    let (a_step, _) = mint.text("answer");
    let (a_final, _) = mint.text("answer");
    install(
        name_a.clone(),
        Script {
            turns: vec![
                turn(vec![a_step, ScriptedPart::ToolCall(mint.call("call_a"))]),
                turn(vec![a_final]),
            ],
        },
    )
    .await?;
    let name_b = mint.next(&format!("crash-{point}-b"));
    let (b_step, step_text) = mint.text("step");
    let (b_final, final_text) = mint.text("final");
    let b_call = mint.call("call_b");
    // At StepRecorded, B first runs one finished turn, so its history_version can be
    // read before the kill and compared after the recovery.
    let earlier_b = point == points::STEP_RECORDED;
    let mut b_turns = Vec::new();
    if earlier_b {
        b_turns.push(turn(vec![mint.text("earlier").0]));
    }
    b_turns.push(turn(vec![b_step, ScriptedPart::ToolCall(b_call.clone())]));
    b_turns.push(turn(vec![b_final]));
    install(name_b.clone(), Script { turns: b_turns }).await?;

    let handle = driver
        .spawn(&root)
        .await
        .map_err(|e| format!("spawning: {e}"))?;
    let route_a = subject
        .session_route(handle.inner(), &name_a, &owner)
        .await
        .map_err(|e| format!("opening the route of {name_a}: {e}"))?;
    let prompt_a = mint.next("prompt");
    let params_a = send_params(subject, &name_a, true, &prompt_a, &mint.next("send"), None);
    let reply: SendReply = decode(
        "session.send",
        expect_ok(
            "session A's send",
            call(&route_a, ops::SESSION_SEND, params_a).await?,
        )?,
    )?;
    wait_run_end(subject, &route_a, declared, None, &reply).await?;
    let (_, before_a) = read_all(&route_a).await?;

    let route_b = subject
        .session_route(handle.inner(), &name_b, &owner)
        .await
        .map_err(|e| format!("opening the route of {name_b}: {e}"))?;
    let mut earlier_run = None;
    let mut before_b = Vec::new();
    let mut history_version_before_b = None;
    if earlier_b {
        let params = send_params(
            subject,
            &name_b,
            true,
            &mint.next("earlier"),
            &mint.next("send"),
            None,
        );
        let reply: SendReply = decode(
            "session.send",
            expect_ok(
                "session B's earlier send",
                call(&route_b, ops::SESSION_SEND, params).await?,
            )?,
        )?;
        wait_run_end(subject, &route_b, declared, None, &reply).await?;
        let head_before = head(&route_b).await?;
        history_version_before_b = Some(head_before.history_version);
        earlier_run = head_before.last_run_state.map(|last| last.run_id);
        before_b = read_all(&route_b).await?.1;
    }
    let prompt = mint.next("prompt");
    let params_b = send_params(
        subject,
        &name_b,
        !earlier_b,
        &prompt,
        &mint.next("send"),
        None,
    );
    let params_b = prepare_send(&route_b, params_b).await?;
    let trigger: Trigger<'_> = {
        let route_b = &route_b;
        let params = params_b.clone();
        let earlier_run = earlier_run.clone();
        Box::pin(async move {
            if request(route_b, ops::SESSION_SEND, params).await.is_err() {
                return;
            }
            for _ in 0..MAX_POLLS {
                match head(route_b).await {
                    Err(_) => return,
                    Ok(head) => {
                        if head.last_run_state.is_some_and(|last| {
                            Some(&last.run_id) != earlier_run.as_ref()
                                && RunState::parse(&last.state).is_terminal()
                        }) {
                            return;
                        }
                    }
                }
                subject.pause().await;
            }
        })
    };
    drop(route_a);
    driver
        .kill_at(handle, &KillPoint::new(point), trigger)
        .await
        .map_err(|e| format!("killing at {point}: {e}"))?;
    drop(route_b);
    let invocations_at_kill = subject.tool_invocations(&b_call.arguments).await;

    let handle = driver
        .restart(&root)
        .await
        .map_err(|e| format!("restarting after {point}: {e}"))?;
    let route_a = subject
        .session_route(handle.inner(), &name_a, &owner)
        .await
        .map_err(|e| format!("reopening {name_a}: {e}"))?;
    let route_b = subject
        .session_route(handle.inner(), &name_b, &owner)
        .await
        .map_err(|e| format!("reopening {name_b}: {e}"))?;
    let recovered_run = if point == points::ADMITTED {
        None
    } else {
        let mut recovered = None;
        for _ in 0..MAX_POLLS {
            if let Some(last) = head(&route_b).await?.last_run_state {
                if Some(&last.run_id) != earlier_run.as_ref()
                    && RunState::parse(&last.state).is_terminal()
                {
                    recovered = Some(last.run_id);
                    break;
                }
            }
            subject.pause().await;
        }
        Some(recovered.ok_or_else(|| {
            format!("the run cut at {point} did not end after restart without a send retry")
        })?)
    };
    let retry: SendReply = decode(
        "the retried send",
        expect_ok(
            "B's first send, retried after the restart",
            request(&route_b, ops::SESSION_SEND, params_b).await?,
        )?,
    )?;
    let ended = wait_run_end(subject, &route_b, declared, earlier_run.as_deref(), &retry).await?;
    if recovered_run.is_some_and(|id| id != ended.run_id) {
        return Err("the retried send did not preserve the recovered run id".into());
    }
    let (_, after_a) = read_all(&route_a).await?;
    let (_, after_b) = read_all(&route_b).await?;
    let head_b = head(&route_b).await?;
    let invocations_after = subject.tool_invocations(&b_call.arguments).await;
    let run_result = match (
        &head_b.last_run_state,
        declared.contains(&Capability::RunOps),
    ) {
        (Some(last), true) => Some(run_result(&route_b, &last.run_id).await?),
        _ => None,
    };
    Ok(CrashObservation {
        history_version_before_b,
        before_a,
        after_a,
        after_b,
        head_b,
        retry,
        invocations_at_kill,
        invocations_after,
        run_result,
        prompt,
        step_text,
        call: b_call,
        final_text,
        before_b,
    })
}

/// Check `case` against the scenario observed at `point`.
pub fn check(
    case: &str,
    point: &str,
    observed: &CrashObservation,
    declared: &BTreeSet<Capability>,
) -> Result<(), String> {
    if case == INTERRUPTED_CASE {
        let result = observed
            .run_result
            .as_ref()
            .ok_or("the scenario read no run.result for the cut run")?;
        if result.run_state() != RunState::Interrupted {
            return Err(format!(
                "the run cut at {point} answers run.result {}, not interrupted",
                result.state
            ));
        }
        return check_crash_reason("run.result", result.reason.as_deref(), declared);
    }
    common(point, observed)?;
    let b = &observed.after_b;
    let last = observed
        .head_b
        .last_run_state
        .as_ref()
        .expect("common checked the last run");
    let invoked = observed.invocations_after;
    let result_text = result_marker(&observed.call);
    if matches!(
        point,
        points::SEND_RECORDED | points::STEP_RECORDED | points::TOOL_RESULT_RECORDED
    ) {
        if RunState::parse(&last.state) != RunState::Completed {
            return Err(format!(
                "the run cut at {point} must continue to completion, not end {}",
                last.state
            ));
        }
        expect_holding(b, &observed.final_text, 1, "the continued run's final text")?;
    }
    match point {
        points::SEND_RECORDED => {
            if observed.invocations_at_kill != 0 || invoked != 1 {
                return Err(format!(
                    "the call must run once after recovery, not {} times by the kill and {invoked} times in all",
                    observed.invocations_at_kill
                ));
            }
        }
        points::STEP_RECORDED => {
            if observed.invocations_at_kill != 0 {
                return Err(format!(
                    "the call ran {} times before its dispatch intent was durable",
                    observed.invocations_at_kill
                ));
            }
            if invoked != 1 {
                return Err(format!(
                    "recovery requires exactly one dispatch: the call ran {invoked} times"
                ));
            }
            if observed.history_version_before_b != Some(observed.head_b.history_version)
                || !observed.before_b.iter().all(|before| b.contains(before))
            {
                return Err("recovery changed earlier messages or history_version".into());
            }
            expect_kept_step(b, observed)?;
            expect_holding(b, &result_text, 1, "the dispatched call's result")?;
            result_before_turn(b, &observed.call.tool_call_id, &observed.final_text)?;
        }
        points::DISPATCH_INTENT => {
            if observed.invocations_at_kill > 1 || invoked != observed.invocations_at_kill {
                return Err(format!(
                    "the call with a durable dispatch intent ran {} times by the kill and {invoked} times in all; it is never re-dispatched",
                    observed.invocations_at_kill
                ));
            }
            if RunState::parse(&last.state) != RunState::Interrupted {
                return Err(format!(
                    "the run cut at its dispatch intent ended {}, not interrupted",
                    last.state
                ));
            }
            check_crash_reason("session.head", last.reason.as_deref(), declared)?;
            if holding(b, tool_result_reasons::OUTCOME_UNKNOWN) == 0 {
                return Err("no message closes the cut call with outcome_unknown".into());
            }
            expect_holding(b, &observed.final_text, 0, "a later model turn's text")?;
            if declared.contains(&Capability::DispatchAttribution) {
                match entries_for(b, &observed.call.tool_call_id).as_slice() {
                    [entry] if !entry.indeterminate && entry.call_key.is_some() => {}
                    other => {
                        return Err(format!(
                            "after its outcome_unknown close the cut call's entries are {other:?}, not one closed entry with its call_key"
                        ))
                    }
                }
                let keys = |messages: &[ReadMessage]| -> Vec<(u64, String, Option<String>)> {
                    messages
                        .iter()
                        .flat_map(|m| {
                            m.tool_calls.iter().map(move |e| {
                                (m.ordinal, e.tool_call_id.clone(), e.call_key.clone())
                            })
                        })
                        .collect()
                };
                let before = keys(&observed.before_a);
                let after: Vec<_> = keys(&observed.after_a)
                    .into_iter()
                    .filter(|(ordinal, ..)| observed.before_a.iter().any(|m| m.ordinal == *ordinal))
                    .collect();
                if before.is_empty() || before != after {
                    return Err(format!(
                        "call_keys read before the kill {before:?} differ after it: {after:?}"
                    ));
                }
            }
        }
        points::TOOL_RESULT_RECORDED => {
            if invoked != 1 {
                return Err(format!(
                    "the call whose result was durable ran {invoked} times; resume replays it without calling the tool again"
                ));
            }
            expect_holding(b, &result_text, 1, "the recorded tool result")?;
            if declared.contains(&Capability::DispatchAttribution)
                && entries_for(b, &observed.call.tool_call_id)
                    .iter()
                    .any(|entry| entry.indeterminate)
            {
                return Err("the call whose result was durable is read as indeterminate".into());
            }
        }
        points::TERMINAL => {
            if RunState::parse(&last.state) != RunState::Completed {
                return Err(format!(
                    "the run whose completed terminal was durable reads {} after the restart",
                    last.state
                ));
            }
            if invoked != 1 {
                return Err(format!("the finished run's call ran {invoked} times"));
            }
            expect_holding(b, &observed.final_text, 1, "the final turn's text")?;
        }
        _ => {}
    }
    Ok(())
}

fn check_crash_reason(
    surface: &str,
    reason: Option<&str>,
    declared: &BTreeSet<Capability>,
) -> Result<(), String> {
    if declared.contains(&Capability::InterruptReason)
        && reason != Some(interrupt_reasons::RUNNER_CRASH)
    {
        return Err(format!(
            "{surface} reason is {reason:?}, not runner_crash after the unresolved dispatch"
        ));
    }
    Ok(())
}

/// The guarantees every point shares: session A's messages read before the
/// kill read the same after it, ordinals and mids are each used once, B's
/// retried send is answered and nothing of B is written twice, and B's run
/// has one terminal state that is not `cancelled`.
fn common(point: &str, observed: &CrashObservation) -> Result<(), String> {
    for message in &observed.before_a {
        match observed
            .after_a
            .iter()
            .find(|after| after.ordinal == message.ordinal)
        {
            Some(after) if after == message => {}
            other => {
                return Err(format!(
                    "ordinal {} read {message:?} before the kill at {point} and {other:?} after it",
                    message.ordinal
                ))
            }
        }
    }
    check_unique("session A after the restart", &observed.after_a)?;
    check_unique("session B after the restart", &observed.after_b)?;
    let b = &observed.after_b;
    expect_holding(b, &observed.prompt, 1, "the retried prompt")?;
    for (marker, what) in [
        (&observed.step_text, "the first step's text"),
        (&result_marker(&observed.call), "the tool result"),
        (&observed.final_text, "the final step's text"),
    ] {
        let copies = holding(b, marker);
        if copies > 1 {
            return Err(format!("{what} is written in {copies} messages"));
        }
    }
    let last = observed
        .head_b
        .last_run_state
        .as_ref()
        .ok_or("session B has no last run after the restart")?;
    let state = RunState::parse(&last.state);
    if state == RunState::Cancelled {
        return Err(format!(
            "the run cut by the kill at {point} ended cancelled; a cut run is never cancelled"
        ));
    }
    if !state.is_terminal() {
        return Err(format!(
            "session B's last run is {}, not terminal",
            last.state
        ));
    }
    if let Some(run_id) = &observed.retry.run_id {
        if run_id != &last.run_id {
            return Err(format!(
                "the retried send names run {run_id}, but the session's last run is {}",
                last.run_id
            ));
        }
    }
    Ok(())
}

fn expect_holding(
    messages: &[ReadMessage],
    marker: &str,
    copies: usize,
    what: &str,
) -> Result<(), String> {
    let found = holding(messages, marker);
    if found == copies {
        Ok(())
    } else {
        Err(format!(
            "{what} is written in {found} messages, not {copies}"
        ))
    }
}

fn contains_id(value: &serde_json::Value, id: &str) -> bool {
    match value {
        serde_json::Value::String(text) => text == id,
        serde_json::Value::Array(values) => values.iter().any(|v| contains_id(v, id)),
        serde_json::Value::Object(values) => values.values().any(|v| contains_id(v, id)),
        _ => false,
    }
}

fn expect_kept_step(messages: &[ReadMessage], observed: &CrashObservation) -> Result<(), String> {
    match entries_for(messages, &observed.call.tool_call_id).as_slice() {
        [entry] if !entry.indeterminate => {}
        other => {
            return Err(format!(
                "the never-sent call must have indeterminate: false; entries are {other:?}"
            ))
        }
    }
    expect_holding(messages, &observed.step_text, 1, "the durable step's text")
}

/// Result bodies are runner-specific. Join a non-call message to the call
/// through its model id or attributed call key, without inspecting result content.
fn result_before_turn(
    messages: &[ReadMessage],
    call_id: &str,
    later_text: &str,
) -> Result<(), String> {
    expect_holding(messages, later_text, 1, "the later assistant turn")?;
    let later = messages
        .iter()
        .find(|m| holding(std::slice::from_ref(m), later_text) == 1)
        .expect("checked later turn");
    let entries = entries_for(messages, call_id);
    let key = entries.first().and_then(|entry| entry.call_key.as_deref());
    let results: Vec<_> = messages
        .iter()
        .filter(|m| {
            m.tool_calls.is_empty()
                && (contains_id(&m.message, call_id)
                    || key.is_some_and(|key| contains_id(&m.message, key)))
        })
        .collect();
    match results.as_slice() {
        [result] if result.ordinal < later.ordinal => Ok(()),
        _ => Err(format!("dangling call {call_id}: expected one result before the later assistant turn at ordinal {}, found result ordinals {:?}",
            later.ordinal, results.iter().map(|m| m.ordinal).collect::<Vec<_>>())),
    }
}
