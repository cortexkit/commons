//! End-of-turn reminders, observed from the management route and model ingress.

use std::{collections::BTreeSet, path::Path, pin::pin, time::Duration};

use cortexkit_role_harness::{CrashDriver, KillPoint, RouteStamp};
use cortexkit_role_llm_runner::{
    answer_check::{AnswerCheck, HOST_CODE, PLAN_ANSWER_CHECK_FIELD},
    capabilities as groups,
    delivery_order::PlanSender,
    errors,
    live::LiveEvent,
    ops,
    run::{states, RunError, RunResult, RunStatus},
    send::SendReply,
    subscribe::SubscribeFrom,
};
use futures_util::future::{select, Either};
use serde_json::{json, Map, Value};
use tokio::time::timeout;

use crate::{
    cases::{Case, Ending, Session},
    drive::{
        call, decode, expect_error, expect_field, expect_ok, run_result, wait_send_run_after, Mint,
        MAX_POLLS,
    },
    live::stream,
    send_helpers::{params, stamp_module},
    Capability, CardWithdrawalBudgetPeer, LlmRunnerSubject, ModelRequestObservation, RunnerRoute,
    Script, ScriptedPart, ScriptedToolCall, ScriptedToolOutcome, ScriptedTurn, SCRIPTED_TOOL,
};

/// Crash after storing the model's natural end, before writing the reminder.
pub const ANSWER_CHECK_AFTER_END: &str = "AnswerCheckAfterEnd";
/// Crash after committing the reminder and its once flag, before sending the next request.
pub const ANSWER_CHECK_AFTER_REMINDER: &str = "AnswerCheckAfterReminder";
/// Crash after recording the extra step's exhausted failure, before sealing the run.
pub const ANSWER_CHECK_AFTER_FAILURE: &str = "AnswerCheckAfterFailure";

pub(crate) const ONCE: &str = "answer_check_reminds_once";
pub(crate) const ANSWERED: &str = "answer_check_answered";
pub(crate) const FAILED_CALL: &str = "answer_check_failed_call_is_no_answer";
pub(crate) const LAST_REPLY: &str = "answer_check_message_during_the_last_reply";
pub(crate) const LATE_RESULT: &str = "answer_check_result_after_message";
pub(crate) const PERSON_ONLY: &str = "answer_check_only_a_persons_message_counts";
pub(crate) const WAITING_FIRST: &str = "answer_check_waiting_message_goes_first";
pub(crate) const NEVER_WAITS: &str = "answer_check_never_waits";
pub(crate) const STRUCTURED: &str = "answer_check_not_for_other_endings_structured";
pub(crate) const STEP_LIMIT: &str = "answer_check_not_for_other_endings_step_limit";
pub(crate) const CANCELLED: &str = "answer_check_not_for_other_endings_cancelled";
pub(crate) const FORK: &str = "answer_check_not_for_other_endings_fork";
pub(crate) const RESTART: &str = "answer_check_restart";
pub(crate) const RESTART_FAILURE: &str = "answer_check_restart_after_failure";
pub(crate) const KEEPS_BYTES: &str = "answer_check_keeps_its_bytes";
pub(crate) const WRONG_PLANS: &str = "answer_check_refuses_wrong_plans";
pub(crate) const UNDECLARED: &str = "answer_check_undeclared_plan_refused";
pub(crate) const NO_TOOL: &str = "answer_check_no_tool_no_check";
pub(crate) const FAILED_STEP: &str = "answer_check_extra_step_fails_before_output";

const MANAGEMENT_TIMEOUT: Duration = Duration::from_secs(30);
const NO_WAIT_TIMEOUT: Duration = Duration::from_secs(5);
/// The first send also starts the runner's own program, which takes most of
/// this on a slow machine and says nothing about the extra step.
const FIRST_STEP_TIMEOUT: Duration = Duration::from_secs(60);
const FIRST: &str = "Unsent work note.";
const LAST: &str = "Done.";
const REMINDER: &str = "Please use the answer tool.\n\n  Not a work note — thank you.\n";
const ABSENT_TOOL: &str = "not_offered_answer_tool";

type Check<T = ()> = Result<T, String>;

fn unavailable(what: &str) -> Ending {
    Ending::Inapplicable(format!("adapter does not supply {what}"))
}

fn text(text: &str) -> ScriptedTurn {
    ScriptedTurn::new(vec![ScriptedPart::Text(text.into())])
}

fn member(tool: &str) -> Value {
    json!(AnswerCheck::new(tool, REMINDER).expect("valid fixture member"))
}

fn fields<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    member: Value,
    sender: Option<(&RouteStamp, bool)>,
) -> Check<Option<Map<String, Value>>> {
    let mut members = Map::from_iter([("answer_check".into(), member)]);
    if let Some((stamp, person)) = sender {
        let sender = PlanSender::new(stamp_module("answer_check", stamp)?).with_idle_start();
        let sender = if person { sender.with_person() } else { sender };
        members.insert("senders".into(), json!([sender]));
    }
    plan_fields(case, session, &members)
}

fn plan_fields<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    members: &Map<String, Value>,
) -> Check<Option<Map<String, Value>>> {
    let Some(fields) = case
        .subject
        .send_fields_with_plan(&session.name, true, members)
    else {
        return Ok(None);
    };
    if members
        .iter()
        .any(|(key, value)| fields.get("plan").and_then(|plan| plan.get(key)) != Some(value))
    {
        return Err("first-send fixture did not preserve the answer_check plan members".into());
    }
    Ok(Some(fields))
}

async fn send<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &mut Session<S::Route>,
    fields: Option<&Map<String, Value>>,
    prompt: &str,
    extra: Value,
) -> Check<(String, SendReply)> {
    let id = case.mint.next("send");
    let request = params(
        case,
        session,
        fields,
        prompt,
        &id,
        extra.as_object().unwrap(),
    );
    let reply = timeout(
        MANAGEMENT_TIMEOUT,
        call(&session.route, ops::SESSION_SEND, request),
    )
    .await
    .map_err(|_| "session.send did not reply")??;
    let reply = decode("session.send", expect_ok("session.send", reply)?)?;
    session.first.get_or_insert((id.clone(), prompt.into()));
    Ok((id, reply))
}

async fn run_id<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    receipt: (String, SendReply),
    previous: Option<&str>,
) -> Check<String> {
    let (id, reply) = receipt;
    wait_send_run_after(
        case.subject,
        &session.route,
        case.declared,
        &id,
        &reply,
        previous,
    )
    .await
}

async fn status(route: &impl RunnerRoute, run: &str) -> Check<RunStatus> {
    let reply = call(route, ops::RUN_STATUS, json!({"run_id": run})).await?;
    decode("run.status", expect_ok("run.status", reply)?)
}

async fn end<S: LlmRunnerSubject>(
    subject: &S,
    route: &impl RunnerRoute,
    run: &str,
    expected: &str,
) -> Check<RunResult> {
    for _ in 0..MAX_POLLS {
        let result = run_result(route, run).await?;
        if result.state == states::PAUSED || result.awaits.is_some() {
            return Err(format!(
                "run exposed paused or awaits instead of ending {expected}: {result:?}"
            ));
        }
        if result.run_state().is_terminal() {
            return if result.run_id == run && result.state == expected {
                Ok(result)
            } else {
                Err(format!(
                    "expected run {run} to end {expected}, got {result:?}"
                ))
            };
        }
        subject.pause().await;
    }
    Err(format!("run did not end {expected}"))
}

fn final_text(result: &RunResult, expected: &str) -> Check {
    if result
        .final_message
        .as_ref()
        .map(|message| message.text.as_str())
        != Some(expected)
    {
        return Err(format!(
            "run.result did not return the last assistant reply {expected:?}"
        ));
    }
    Ok(())
}

async fn requests<S: LlmRunnerSubject>(
    subject: &S,
    session: &str,
) -> Check<Vec<ModelRequestObservation>> {
    subject.model_requests(session).await.map_err(|e| e.message)
}

async fn model_fixture<S: LlmRunnerSubject>(subject: &S, session: &str) -> Check<bool> {
    match requests(subject, session).await {
        Ok(before) if before.is_empty() => Ok(true),
        Ok(_) => Err("fresh scripted session already had model requests".into()),
        Err(e) if e == "model request observation is not implemented" => Ok(false),
        Err(e) => Err(e),
    }
}

fn model_count(
    requests: &[ModelRequestObservation],
    count: usize,
    tool: &str,
    offered: bool,
) -> Check {
    if requests.len() != count {
        return Err(format!(
            "expected {count} model requests, got {}",
            requests.len()
        ));
    }
    if requests[0].tools.iter().any(|name| name == tool) != offered {
        return Err(format!(
            "fixture expected answer tool {tool:?} offered: {offered}"
        ));
    }
    Ok(())
}

async fn reminder_rows(route: &impl RunnerRoute, run: &str, expected: usize) -> Check {
    let reply = call(
        route,
        ops::SESSION_HISTORY,
        json!({"form":"display", "limit":50}),
    )
    .await?;
    let page = expect_ok("session.history display", reply)?;
    let rows = page["messages"]
        .as_array()
        .ok_or("display page omitted messages")?;
    let reminders: Vec<_> = rows
        .iter()
        .filter(|entry| {
            let row = &entry["row"];
            row["text"] == REMINDER
                || row["parts"]
                    .as_array()
                    .is_some_and(|parts| parts.iter().any(|part| part["host_code"] == HOST_CODE))
        })
        .collect();
    if reminders.len() != expected {
        return Err(format!(
            "expected {expected} stored reminders, got {}",
            reminders.len()
        ));
    }
    if reminders.is_empty() {
        return Ok(());
    }
    let raw = crate::read_display_facts::raw_history_values(route).await?;
    for entry in reminders {
        let row = &entry["row"];
        if row.get("sender").is_some() {
            return Err("stored reminder has a sender".into());
        }
        let stored = raw
            .iter()
            .find(|raw| raw["mid"] == entry["mid"])
            .ok_or("display reminder has no stored row")?;
        if stored.get("sender").is_some() {
            return Err("stored reminder has a sender".into());
        }
        if stored["run"]["run_id"] != run || row["text"] != REMINDER
            || !row["parts"].as_array().is_some_and(|parts| matches!(parts.as_slice(), [part]
                if part["type"] == "text" && part["text"] == REMINDER && part["host"] == true && part["host_code"] == HOST_CODE))
        {
            return Err(format!("stored reminder must keep its exact text, run id, host mark and host_code: {row}"));
        }
    }
    Ok(())
}

fn position(request: &ModelRequestObservation, text: &str) -> Check<(usize, usize)> {
    let mut found = request
        .rendered
        .iter()
        .enumerate()
        .flat_map(|(part, s)| s.match_indices(text).map(move |(offset, _)| (part, offset)));
    match (found.next(), found.next()) {
        (Some(position), None) => Ok(position),
        _ => Err(format!(
            "model request did not carry exactly one unchanged copy of {text:?}"
        )),
    }
}

fn ordered(request: &ModelRequestObservation, before: &str, after: &str) -> Check {
    if position(request, before)? >= position(request, after)? {
        return Err(format!(
            "model request did not put {before:?} before {after:?}"
        ));
    }
    Ok(())
}

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let describe = case.checked_describe().await?;
    let declared = describe.declares(groups::ANSWER_CHECK);
    if declared == (name == UNDECLARED) {
        return Ok(Ending::Inapplicable(
            if declared {
                "answer_check is declared on the wire"
            } else {
                "answer_check is not declared on the wire"
            }
            .into(),
        ));
    }
    if matches!(name, WRONG_PLANS | UNDECLARED) {
        return wrong_plans(case, name == UNDECLARED).await;
    }
    if !case.declared.contains(&Capability::RenderedModelInput) {
        return Ok(unavailable("ordered rendered model input"));
    }
    match name {
        ONCE | KEEPS_BYTES | NO_TOOL | FAILED_STEP => plain(case, name).await,
        ANSWERED | FAILED_CALL => calls(case, name).await,
        LAST_REPLY | LATE_RESULT | WAITING_FIRST => joins(case, name).await,
        PERSON_ONLY => person_only(case).await,
        NEVER_WAITS => never_waits(case).await,
        STRUCTURED | STEP_LIMIT | CANCELLED | FORK => other_ending(case, name).await,
        _ => Err(format!("unknown answer_check case {name}")),
    }
}

async fn wrong_plans<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    undeclared: bool,
) -> Check<Ending> {
    let mut members = vec![(
        "valid member on an undeclared runner",
        member(SCRIPTED_TOOL),
    )];
    if !undeclared {
        members = vec![
            ("null member", Value::Null),
            (
                "unknown member",
                json!({"tool":SCRIPTED_TOOL,"text":REMINDER,"extra":true}),
            ),
            ("empty text", json!({"tool":SCRIPTED_TOOL,"text":""})),
            (
                "whitespace-only text",
                json!({"tool":SCRIPTED_TOOL,"text":" \n"}),
            ),
        ];
    }
    for (label, member) in members {
        let session = case.open("wrong-plan", Script::default()).await?;
        let Some(fields) = fields(case, &session, member, None)? else {
            return Ok(unavailable("first-send plan injection"));
        };
        let Some(before) = case
            .subject
            .call_yield_admission_state(&session.name)
            .await
            .map_err(|e| e.message)?
        else {
            return Ok(unavailable("an independent admission-state snapshot"));
        };
        let request = params(
            case,
            &session,
            Some(&fields),
            "do not write",
            &case.mint.next("send"),
            &Map::new(),
        );
        let error = expect_error(
            label,
            call(&session.route, ops::SESSION_SEND, request).await?,
        )?;
        expect_field(
            label,
            &error,
            errors::INVALID_PARAMS,
            PLAN_ANSWER_CHECK_FIELD,
        )?;
        let after = case
            .subject
            .call_yield_admission_state(&session.name)
            .await
            .map_err(|e| e.message)?;
        if after.as_ref() != Some(&before) {
            return Err(format!("{label} wrote admission state"));
        }
    }
    Ok(Ending::Passed)
}

fn failure_turn() -> ScriptedTurn {
    ScriptedTurn::default().with_model_failure(
        RunError::new(
            "transient",
            "Test provider unavailable before returning any output",
            errors::provider_codes::PROVIDER_ERROR,
        )
        .with_status(503),
    )
}

fn failure_script() -> Vec<ScriptedTurn> {
    // Keep failing if the ordinary step retries. No retry can accidentally
    // consume a scripted success and thereby turn this into an ordinary step.
    std::iter::once(text(FIRST))
        .chain(std::iter::repeat_with(failure_turn).take(16))
        .collect()
}

async fn plain<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let known_tool = name != NO_TOOL;
    let tool = if known_tool {
        SCRIPTED_TOOL
    } else {
        ABSENT_TOOL
    };
    let mut turns = if name == FAILED_STEP {
        failure_script()
    } else {
        vec![text(FIRST), text(LAST)]
    };
    if name == KEEPS_BYTES {
        turns.push(text("Following turn."));
    }
    if name == FAILED_STEP && !case.subject.supports_model_failure_fixture() {
        return Ok(unavailable("a terminal model failure before output"));
    }
    let mut session = case.open(name, Script { turns }).await?;
    let stamp = case.subject.owner_stamp();
    let Some(fields) = fields(case, &session, member(tool), Some((&stamp, true)))? else {
        return Ok(unavailable("first-send plan injection"));
    };
    if !model_fixture(case.subject, &session.name).await? {
        return Ok(unavailable("model request observations"));
    }
    if name == ONCE
        && !case
            .subject
            .hold_model_request(&session.name, 2)
            .await
            .map_err(|e| e.message)?
    {
        return Ok(unavailable("a hold on the reminder's model request"));
    }
    let receipt = send(
        case,
        &mut session,
        Some(&fields),
        "Person's first message.",
        json!({}),
    )
    .await?;
    let id = run_id(case, &session, receipt, None).await?;
    if name == ONCE {
        let held = async {
            await_held(case.subject, &session.name).await?;
            if status(&session.route, &id).await?.run_state().is_terminal() {
                return Err("run.status exposed an ended state during the extra request".into());
            }
            lifetime(&session.route, &id, false).await?;
            reminder_rows(&session.route, &id, 1).await
        }
        .await;
        let release = case
            .subject
            .release_model_step(&session.name)
            .await
            .map_err(|e| e.message);
        held?;
        release?;
    }
    let finished = end(case.subject, &session.route, &id, states::COMPLETED).await?;
    let observed = requests(case.subject, &session.name).await?;
    if name == FAILED_STEP {
        failed_requests(&observed)?;
        if case.declared.contains(&Capability::RunStatus) {
            let current = status(&session.route, &id).await?;
            if current.state != states::COMPLETED
                || current.awaits.is_some()
                || current.error.is_some()
            {
                return Err(format!(
                    "failed extra request left a non-completed run.status or awaits: {current:?}"
                ));
            }
        }
    } else {
        model_count(&observed, if known_tool { 2 } else { 1 }, tool, known_tool)?;
    }
    final_text(
        &finished,
        if known_tool && name != FAILED_STEP {
            LAST
        } else {
            FIRST
        },
    )?;
    reminder_rows(&session.route, &id, usize::from(known_tool)).await?;
    if known_tool {
        ordered(&observed[1], FIRST, REMINDER)?;
        if let Some(expected) = case.subject.answer_check_system_after_reply(&session.name) {
            let system = observed[1]
                .system_text
                .as_ref()
                .ok_or("adapter did not record request authority")?;
            if system.iter().any(|s| s.contains(REMINDER)) != expected {
                return Err("reminder used the wrong authority for the provider route".into());
            }
        }
    }
    if name == ONCE {
        lifetime(&session.route, &id, true).await?;
        check_step_events(case, &session, &id).await?;
    }
    if name == KEEPS_BYTES {
        let receipt = send(
            case,
            &mut session,
            None,
            "Following message.",
            json!({"notice":true}),
        )
        .await?;
        let next = run_id(case, &session, receipt, Some(&id)).await?;
        if next == id {
            return Err("following turn did not start its own run".into());
        }
        end(case.subject, &session.route, &next, states::COMPLETED).await?;
        let later = requests(case.subject, &session.name).await?;
        model_count(&later, 3, tool, true)?;
        let original = position(&observed[1], REMINDER)?;
        if position(&later[2], REMINDER)? != original {
            return Err("later request moved the stored reminder".into());
        }
        ordered(&later[2], REMINDER, LAST)?;
        reminder_rows(&session.route, &id, 1).await?;
    }
    Ok(Ending::Passed)
}

fn failed_requests(observed: &[ModelRequestObservation]) -> Check {
    if observed.len() < 2 {
        return Err("the failing extra request never reached the provider".into());
    }
    if !observed[0].tools.iter().any(|name| name == SCRIPTED_TOOL) {
        return Err("failure fixture did not offer the answer tool".into());
    }
    for request in &observed[1..] {
        ordered(request, FIRST, REMINDER)?;
        if request.model != observed[0].model {
            return Err("failed extra step switched model or provider".into());
        }
    }
    Ok(())
}

async fn await_held<S: LlmRunnerSubject>(subject: &S, name: &str) -> Check {
    timeout(MANAGEMENT_TIMEOUT, subject.await_model_step(name))
        .await
        .map_err(|_| "held model request did not reach the model")?
        .map_err(|e| e.message)
}

async fn lifetime(route: &impl RunnerRoute, run: &str, ended: bool) -> Check {
    let mut transitions = Vec::new();
    for frame in stream(route, SubscribeFrom::Start).await? {
        match frame.event {
            Some(LiveEvent::RunStarted(event)) => transitions.push((event.run_id, "run_started")),
            Some(LiveEvent::RunFinished(event)) => transitions.push((event.run_id, "run_finished")),
            _ => {}
        }
    }
    let mut expected = vec![(run.to_owned(), "run_started")];
    if ended {
        expected.push((run.to_owned(), "run_finished"));
    }
    if transitions != expected {
        return Err(format!(
            "unexpected run_started/run_finished ordering for the extra request: {transitions:?}"
        ));
    }
    Ok(())
}

async fn check_step_events<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    id: &str,
) -> Check {
    if !case.declared.contains(&Capability::StepEvents) {
        return Ok(());
    }
    let evidence = case
        .subject
        .step_event_observation(case.handle.inner(), &session.name)
        .await
        .map_err(|e| e.message)?;
    let mut ids = BTreeSet::new();
    for event in evidence.published {
        let body = serde_json::to_vec(&event.body).expect("JSON body serializes");
        let step =
            cortexkit_role_llm_runner::step_events::decode_step_finished(&event.subject, &body)
                .map_err(|error| format!("step.finished.v1: {error}"))?;
        if step.run_id == id {
            ids.insert(step.step_id);
        }
    }
    let completed: BTreeSet<_> = evidence
        .recorded
        .into_iter()
        .filter(|record| record.run_id == id && record.completes_step)
        .map(|record| record.step_id)
        .collect();
    if completed.len() != 2 || !completed.is_subset(&ids) {
        return Err(
            "both completed steps of the reminded run must publish step.finished.v1".into(),
        );
    }
    Ok(())
}

fn tool_turn(tool: &ScriptedToolCall) -> ScriptedTurn {
    ScriptedTurn::new(vec![ScriptedPart::ToolCall(tool.clone())])
}

fn no_reminder(observed: &[ModelRequestObservation], label: &str) -> Check {
    if observed
        .iter()
        .any(|request| request.rendered.iter().any(|text| text.contains(REMINDER)))
    {
        return Err(format!(
            "{label}: model request unexpectedly carried the reminder"
        ));
    }
    Ok(())
}

async fn tool_result<S: LlmRunnerSubject>(
    subject: &S,
    route: &impl RunnerRoute,
    request: &ModelRequestObservation,
    tool: &ScriptedToolCall,
    failed: bool,
) -> Check {
    let is_error = if subject.model_reports_tool_result_status() {
        request
            .tool_results
            .iter()
            .find(|result| result.tool_call_id == tool.tool_call_id)
            .map(|result| result.is_error)
    } else {
        crate::read_display_facts::raw_history_values(route)
            .await?
            .iter()
            .find_map(|row| {
                subject.stored_tool_result_is_error(&row["message"], &tool.tool_call_id)
            })
    };
    if is_error != Some(failed) {
        return Err(format!(
            "answer tool result should have is_error={failed}, observed {is_error:?}"
        ));
    }
    Ok(())
}

async fn calls<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let probes: &[&str] = if name == ANSWERED {
        &["successful"]
    } else {
        &["failed", "denied"]
    };
    for &probe in probes {
        let failed = probe != "successful";
        let tool = case.mint.call(probe);
        let mut session = case
            .open(
                probe,
                Script {
                    turns: vec![tool_turn(&tool), text(FIRST), text(LAST)],
                },
            )
            .await?;
        let stamp = case.subject.owner_stamp();
        let Some(fields) = fields(case, &session, member(SCRIPTED_TOOL), Some((&stamp, true)))?
        else {
            return Ok(unavailable("first-send plan injection"));
        };
        if !model_fixture(case.subject, &session.name).await? {
            return Ok(unavailable("model request observations"));
        }
        if probe == "denied"
            && !case
                .subject
                .deny_tool_call(&session.name, &tool.arguments)
                .await
                .map_err(|e| e.message)?
        {
            return Ok(unavailable("a real pre-dispatch denial"));
        }
        if probe == "failed"
            && case
                .subject
                .set_scripted_tool_outcome(
                    &session.name,
                    &tool.arguments,
                    ScriptedToolOutcome::ErrorResult {
                        code: "fixture_error".into(),
                        text: "Answer tool failed.".into(),
                    },
                )
                .await
                .is_err()
        {
            return Ok(unavailable("a provider error result"));
        }
        let receipt = send(
            case,
            &mut session,
            Some(&fields),
            "Person waiting for an answer.",
            json!({}),
        )
        .await?;
        let id = run_id(case, &session, receipt, None).await?;
        let result = end(case.subject, &session.route, &id, states::COMPLETED).await?;
        let observed = requests(case.subject, &session.name).await?;
        model_count(&observed, if failed { 3 } else { 2 }, SCRIPTED_TOOL, true)
            .map_err(|why| format!("{probe} answer tool call: {why}"))?;
        if case.subject.tool_invocations(&tool.arguments).await != usize::from(probe != "denied") {
            return Err(format!(
                "{probe} answer tool call reached the provider the wrong number of times"
            ));
        }
        tool_result(case.subject, &session.route, &observed[1], &tool, failed).await?;
        reminder_rows(&session.route, &id, usize::from(failed)).await?;
        if failed {
            ordered(&observed[2], FIRST, REMINDER)?;
        } else {
            no_reminder(&observed, probe)?;
        }
        final_text(&result, if failed { LAST } else { FIRST })?;
    }
    Ok(Ending::Passed)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Join {
    TextInFlight,
    CallReplyInFlight,
    ResultInFlight,
    WaitingFirst,
}

impl Join {
    fn label(self) -> &'static str {
        match self {
            Self::TextInFlight => "person joined while a text-only reply was being written",
            Self::CallReplyInFlight => "answer call was in a reply already being written",
            Self::ResultInFlight => "answer result arrived after the person joined",
            Self::WaitingFirst => "waiting steer must join first",
        }
    }
}

async fn joins<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let probes: &[Join] = match name {
        LAST_REPLY => &[Join::TextInFlight, Join::CallReplyInFlight],
        LATE_RESULT => &[Join::ResultInFlight],
        WAITING_FIRST => &[Join::WaitingFirst],
        _ => unreachable!(),
    };
    for &probe in probes {
        let ending = join(case, probe)
            .await
            .map_err(|why| format!("{}: {why}", probe.label()))?;
        if let Ending::Inapplicable(_) = ending {
            return Ok(ending);
        }
    }
    Ok(Ending::Passed)
}

async fn join<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    probe: Join,
) -> Check<Ending> {
    let first = case.mint.call("first-answer");
    let mut second = case.mint.call("another-answer");
    second.hold = probe == Join::ResultInFlight;
    let (turns, held_request, sees_steer) = match probe {
        Join::TextInFlight => (
            vec![
                tool_turn(&first),
                text("Old closing reply."),
                text(FIRST),
                text(LAST),
            ],
            2,
            2,
        ),
        Join::CallReplyInFlight | Join::ResultInFlight => (
            vec![
                tool_turn(&first),
                tool_turn(&second),
                text(FIRST),
                text(LAST),
            ],
            2,
            2,
        ),
        Join::WaitingFirst => (
            vec![text("Old closing reply."), tool_turn(&second), text(LAST)],
            1,
            1,
        ),
    };
    let mut session = case.open("join-person", Script { turns }).await?;
    let stamp = case.subject.owner_stamp();
    let Some(fields) = fields(case, &session, member(SCRIPTED_TOOL), Some((&stamp, true)))? else {
        return Ok(unavailable("first-send plan injection"));
    };
    if !model_fixture(case.subject, &session.name).await? {
        return Ok(unavailable("model request observations"));
    }
    if !second.hold
        && !case
            .subject
            .hold_model_request(&session.name, held_request)
            .await
            .map_err(|e| e.message)?
    {
        return Ok(unavailable("a hold on a selected model request"));
    }
    let receipt = send(
        case,
        &mut session,
        Some(&fields),
        "First request from the person.",
        json!({}),
    )
    .await?;
    let id = run_id(case, &session, receipt, None).await?;
    let marker = "Second request from the person.";
    let staged = async {
        if second.hold {
            timeout(
                MANAGEMENT_TIMEOUT,
                case.subject.await_tool_call(&second.arguments),
            )
            .await
            .map_err(|_| "second answer tool call did not reach the provider")?
            .map_err(|e| e.message)?;
        } else {
            await_held(case.subject, &session.name).await?;
        }
        let (send_id, accepted) = send(
            case,
            &mut session,
            None,
            marker,
            json!({"delivery":"steer"}),
        )
        .await?;
        if accepted.run_id.as_ref().is_some_and(|run| run != &id) {
            return Err(
                "steer started a different run, rather than joining the ongoing run".into(),
            );
        }
        timeout(
            MANAGEMENT_TIMEOUT,
            case.subject.send_staged(&session.name, &send_id),
        )
        .await
        .map_err(|_| "steer did not reach staging during the held reply or call")?
        .map_err(|e| e.message)
    }
    .await;
    let released = if second.hold {
        case.subject.release_tool_call(&second.arguments).await
    } else {
        case.subject.release_model_step(&session.name).await
    };
    staged?;
    released.map_err(|e| e.message)?;
    let result = end(case.subject, &session.route, &id, states::COMPLETED).await?;
    let observed = requests(case.subject, &session.name).await?;
    let waiting = probe == Join::WaitingFirst;
    model_count(&observed, if waiting { 3 } else { 4 }, SCRIPTED_TOOL, true)?;
    if !waiting {
        tool_result(case.subject, &session.route, &observed[1], &first, false).await?;
    }
    if probe != Join::TextInFlight {
        tool_result(case.subject, &session.route, &observed[2], &second, false).await?;
    }
    if observed[..sees_steer]
        .iter()
        .any(|request| request.rendered.iter().any(|text| text.contains(marker)))
    {
        return Err("an already dispatched request somehow contained the steer".into());
    }
    position(&observed[sees_steer], marker)?;
    no_reminder(
        &observed[..=sees_steer],
        "the steer goes in before any reminder",
    )?;
    if !waiting {
        ordered(&observed[3], marker, REMINDER)?;
        ordered(&observed[3], FIRST, REMINDER)?;
    }
    reminder_rows(&session.route, &id, usize::from(!waiting)).await?;
    final_text(&result, LAST)?;
    Ok(Ending::Passed)
}

async fn person_only<S: LlmRunnerSubject<Route: RunnerRoute>>(case: &Case<'_, S>) -> Check<Ending> {
    let owner = case.subject.owner_stamp();
    let scoped = if owner
        .scope
        .as_ref()
        .is_some_and(|scope| scope.owner == owner.principal)
    {
        owner.clone()
    } else if let Some((_, scoped)) = case.subject.scoped_session_start_stamps() {
        scoped
    } else {
        return Ok(unavailable("a plain scope owner's route for speaks_for"));
    };
    for (label, marks, stamp) in [
        ("unmarked sender", json!({}), &owner),
        ("notice", json!({"notice":true}), &owner),
        (
            "speaks_for",
            json!({"speaks_for":{"agent_id":"another-agent"}}),
            &scoped,
        ),
    ] {
        // A notice cannot create a session. Seed that session with a turn
        // which did answer the person so its history contains no reminder.
        let is_notice = label == "notice";
        let seed = case.mint.call("seed-answer");
        let mut turns = if is_notice {
            vec![tool_turn(&seed), text("Seed answered.")]
        } else {
            vec![]
        };
        turns.extend([text(FIRST), text(LAST)]);
        let name = case
            .script_session("marked-message", Script { turns })
            .await?;
        let mut session = case.open_stamped(name, stamp).await?;
        let Some(fields) = fields(
            case,
            &session,
            member(SCRIPTED_TOOL),
            Some((stamp, label != "unmarked sender")),
        )?
        else {
            return Ok(unavailable("first-send plan injection"));
        };
        if !model_fixture(case.subject, &session.name).await? {
            return Ok(unavailable("model request observations"));
        }
        let before = if is_notice {
            let seed = send(
                case,
                &mut session,
                Some(&fields),
                "Person's seed message.",
                json!({}),
            )
            .await?;
            let seed_run = run_id(case, &session, seed, None).await?;
            end(case.subject, &session.route, &seed_run, states::COMPLETED).await?;
            Some(seed_run)
        } else {
            None
        };
        let prompt = "Message not spoken by the person.";
        let receipt = send(
            case,
            &mut session,
            (!is_notice).then_some(&fields),
            prompt,
            marks,
        )
        .await?;
        let id = run_id(case, &session, receipt, before.as_deref()).await?;
        if before.as_deref() == Some(id.as_str()) {
            return Err("idle notice did not start a separate run".into());
        }
        let result = end(case.subject, &session.route, &id, states::COMPLETED).await?;
        let observed = requests(case.subject, &session.name).await?;
        model_count(
            &observed,
            if is_notice { 3 } else { 1 },
            SCRIPTED_TOOL,
            true,
        )
        .map_err(|why| format!("{label} must not count as the person's message: {why}"))?;
        position(observed.last().unwrap(), prompt)?;
        no_reminder(&observed, label)?;
        reminder_rows(&session.route, &id, 0).await?;
        final_text(&result, FIRST)?;
    }
    Ok(Ending::Passed)
}

/// The `request_id`s that the budget owner was asked about.
fn questions(journal: &[(String, Value)]) -> BTreeSet<String> {
    journal
        .iter()
        .filter(|(method, _)| method == "budget.verdict")
        .map(|(_, params)| params["request_id"].to_string())
        .collect()
}

async fn never_waits<S: LlmRunnerSubject<Route: RunnerRoute>>(case: &Case<'_, S>) -> Check<Ending> {
    for silent in [false, true] {
        let mut session = case
            .open(
                "spend-on-reminder",
                Script {
                    turns: vec![text(FIRST), text(LAST)],
                },
            )
            .await?;
        let stamp = case.subject.owner_stamp();
        let Some(fields) = fields(case, &session, member(SCRIPTED_TOOL), Some((&stamp, true)))?
        else {
            return Ok(unavailable("first-send plan injection"));
        };
        if !model_fixture(case.subject, &session.name).await? {
            return Ok(unavailable("model request observations"));
        }
        let peer = CardWithdrawalBudgetPeer::answer_check(
            crate::on_spend_limit::limit_value(case.mint.next("limit")),
            silent,
        );
        if !case
            .subject
            .install_card_withdrawal_budget_peer(&session.name, peer.clone())
            .await
            .map_err(|e| e.message)?
        {
            return Ok(unavailable("a scripted spending owner"));
        }
        let observation = async {
            let receipt = send(
                case,
                &mut session,
                Some(&fields),
                "Person's message before spending refusal.",
                json!({}),
            )
            .await?;
            let id = run_id(case, &session, receipt, None).await?;
            let result = end(case.subject, &session.route, &id, states::COMPLETED).await?;
            final_text(&result, FIRST)?;
            Ok::<_, String>(id)
        };
        // The run gets its short time from the moment when the owner is asked
        // about the extra step.
        let too_late = async {
            let _ = timeout(FIRST_STEP_TIMEOUT, async {
                while questions(&peer.requests()).len() < 2 {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await;
            tokio::time::sleep(NO_WAIT_TIMEOUT).await;
        };
        let run = match select(pin!(observation), pin!(too_late)).await {
            Either::Left((run, _)) => Some(run),
            Either::Right(_) => None,
        };
        // Sample before unblocking the owner; a defective runner may change
        // status immediately when its delayed verdict finally arrives.
        let journal = peer.requests();
        peer.release();
        let mut verdicts = journal
            .iter()
            .filter(|(method, _)| method == "budget.verdict");
        let first = &verdicts
            .next()
            .ok_or("budget owner did not receive the first spending question")?
            .1["request_id"];
        let extra: Vec<_> = verdicts
            .filter(|(_, params)| &params["request_id"] != first)
            .collect();
        if extra.is_empty() || extra.iter().any(|(_, params)| params["card"] != "never") {
            return Err("the extra spending question must use card: never and file no card".into());
        }
        let id = run.ok_or(if silent {
            "extra step waited for the silent budget owner"
        } else {
            "extra step did not complete promptly after budget refusal"
        })??;
        let current = status(&session.route, &id).await?;
        if current.state != states::COMPLETED
            || current.awaits.is_some()
            || current.spend_limit.is_some()
        {
            return Err(format!(
                "extra step exposed paused, awaits, or a spending card: {current:?}"
            ));
        }
        for frame in stream(&session.route, SubscribeFrom::Start).await? {
            if matches!(frame.event, Some(LiveEvent::RunPaused(event)) if event.run_id == id) {
                return Err("extra step emitted run_paused".into());
            }
            if frame.frame.body.get("awaits").is_some() {
                return Err("extra step exposed awaits in the live stream".into());
            }
        }
        let observed = requests(case.subject, &session.name).await?;
        model_count(&observed, 1, SCRIPTED_TOOL, true)?;
        reminder_rows(&session.route, &id, 1).await?;
    }
    Ok(Ending::Passed)
}

async fn other_ending<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    if name == FORK {
        return fork(case).await;
    }
    let tool = case.mint.call("cut-by-limit");
    let turns = vec![
        if name == STEP_LIMIT {
            tool_turn(&tool)
        } else {
            text(FIRST)
        },
        text(LAST),
    ];
    let mut session = case.open(name, Script { turns }).await?;
    let stamp = case.subject.owner_stamp();
    let Some(fields) = fields(case, &session, member(SCRIPTED_TOOL), Some((&stamp, true)))? else {
        return Ok(unavailable("first-send plan injection"));
    };
    if !model_fixture(case.subject, &session.name).await? {
        return Ok(unavailable("model request observations"));
    }
    if name == CANCELLED {
        match case.subject.hold_next_model_step(&session.name).await {
            Ok(()) => {}
            Err(e) if e.message == crate::NO_MODEL_HOLD => {
                return Ok(unavailable("a held model reply for cancellation"))
            }
            Err(e) => return Err(e.message),
        }
    }
    let extra = match name {
        STRUCTURED => json!({"structured_output": {
            "mode":"submit_tool", "schema":{"type":"object"}, "name":"answer_check_output"
        }}),
        STEP_LIMIT => json!({"stop_when":{"max_steps":1}}),
        _ => json!({}),
    };
    let receipt = send(
        case,
        &mut session,
        Some(&fields),
        "Person's message in the ending probe.",
        extra,
    )
    .await?;
    let id = run_id(case, &session, receipt, None).await?;
    if name == CANCELLED {
        let cancelled = async {
            await_held(case.subject, &session.name).await?;
            let ack = expect_ok(
                "run.cancel",
                call(&session.route, ops::RUN_CANCEL, json!({"run_id":id})).await?,
            )?;
            if ack != "ack" {
                return Err("cancellation did not acknowledge the active run".to_owned());
            }
            Ok(())
        }
        .await;
        let release = case
            .subject
            .release_model_step(&session.name)
            .await
            .map_err(|e| e.message);
        cancelled?;
        release?;
    }
    let expected = match name {
        STEP_LIMIT => "max_steps",
        CANCELLED => states::CANCELLED,
        _ => states::COMPLETED,
    };
    let result = end(case.subject, &session.route, &id, expected).await?;
    let observed = requests(case.subject, &session.name).await?;
    model_count(&observed, 1, SCRIPTED_TOOL, true)?;
    if name == STRUCTURED
        && (result.structured_output.is_none() || observed[0].submit_result_schema.is_none())
    {
        return Err("structured-output probe did not actually run with structured output".into());
    }
    if name == STEP_LIMIT && case.subject.tool_invocations(&tool.arguments).await != 0 {
        return Err("the pending call ran despite the reached step limit".into());
    }
    no_reminder(&observed, name)?;
    reminder_rows(&session.route, &id, 0).await?;
    Ok(Ending::Passed)
}

async fn fork<S: LlmRunnerSubject<Route: RunnerRoute>>(case: &Case<'_, S>) -> Check<Ending> {
    let seed = case.mint.call("head-answer");
    let mut session = case
        .open(
            FORK,
            Script {
                turns: vec![tool_turn(&seed), text(FIRST), text(LAST)],
            },
        )
        .await?;
    let stamp = case.subject.owner_stamp();
    let module = stamp_module(FORK, &stamp)?;
    let members = json!({
        "answer_check":member(SCRIPTED_TOOL),
        "senders":[PlanSender::new(module).with_idle_start().with_person()],
        "fork_callers":[module]
    });
    let Some(fields) = plan_fields(case, &session, members.as_object().unwrap())? else {
        return Ok(unavailable("a plan with an attested fork caller"));
    };
    match case.subject.raw_model_requests(&session.name).await {
        Ok(before) if before.is_empty() => {}
        Ok(_) => return Err("fresh fork fixture already had model requests".into()),
        Err(e) if e.message == "raw_model_requests is not implemented" => {
            return Ok(unavailable("raw model requests with fork ids"))
        }
        Err(e) => return Err(e.message),
    }
    let receipt = send(
        case,
        &mut session,
        Some(&fields),
        "Person's head message.",
        json!({}),
    )
    .await?;
    let id = run_id(case, &session, receipt, None).await?;
    let finished = end(case.subject, &session.route, &id, states::COMPLETED).await?;
    final_text(&finished, FIRST)?;
    let fork = crate::fork_answer::prepare(&session.route).await?;
    let request = json!({"fork_id":fork, "ask_id":case.mint.next("fork-ask"), "question":"Person's side question."});
    let reply: cortexkit_role_llm_runner::fork_answer::ForkAskReply = decode(
        "session.fork_ask",
        expect_ok(
            "session.fork_ask",
            call(&session.route, ops::SESSION_FORK_ASK, request).await?,
        )?,
    )?;
    if reply.answer != LAST {
        return Err("side question did not return its scripted answer".into());
    }
    let all = case
        .subject
        .raw_model_requests(&session.name)
        .await
        .map_err(|e| e.message)?;
    let [first, second, side] = all.as_slice() else {
        return Err(format!("side question must produce exactly one request after the two head requests; got {} total", all.len()));
    };
    if first.fork_id.is_some() || second.fork_id.is_some() || side.fork_id.as_deref() != Some(&fork)
    {
        return Err(
            "model requests did not distinguish the original run from the side question".into(),
        );
    }
    let body: Value = serde_json::from_slice(&side.body)
        .map_err(|e| format!("fork request was not JSON: {e}"))?;
    if has_text(&body, REMINDER) {
        return Err("side question received a reminder".into());
    }
    reminder_rows(&session.route, &id, 0).await?;
    Ok(Ending::Passed)
}

fn has_text(value: &Value, needle: &str) -> bool {
    match value {
        Value::String(text) => text.contains(needle),
        Value::Array(values) => values.iter().any(|value| has_text(value, needle)),
        Value::Object(object) => object.values().any(|value| has_text(value, needle)),
        _ => false,
    }
}

pub(crate) async fn restart<S: LlmRunnerSubject<Route: RunnerRoute>>(
    subject: &S,
    driver: &mut CrashDriver<'_, S>,
    work_dir: &Path,
    declared: &BTreeSet<Capability>,
    mint: &Mint,
    name: &str,
) -> Check<Ending> {
    let failure = name == RESTART_FAILURE;
    let cuts: &[&str] = if failure {
        &[ANSWER_CHECK_AFTER_FAILURE]
    } else {
        &[ANSWER_CHECK_AFTER_END, ANSWER_CHECK_AFTER_REMINDER]
    };
    for &cut in cuts {
        if !driver
            .declared_points()
            .iter()
            .any(|declared| declared.point == KillPoint::new(cut))
        {
            return Ok(unavailable(&format!("crash cut {cut}")));
        }
    }
    if !declared.contains(&Capability::RenderedModelInput) {
        return Ok(unavailable("ordered rendered model input"));
    }
    if failure && !subject.supports_model_failure_fixture() {
        return Ok(unavailable("a terminal model failure before output"));
    }
    for &cut in cuts {
        let root = work_dir.join(cut);
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let point = KillPoint::new(cut);
        let handle = driver.spawn(&root).await.map_err(|e| e.to_string())?;
        let case = Case {
            subject,
            handle: &handle,
            declared,
            mint,
        };
        if !case
            .checked_describe()
            .await?
            .declares(groups::ANSWER_CHECK)
        {
            return Ok(Ending::Inapplicable(
                "answer_check is not declared on the wire".into(),
            ));
        }
        let stamp = subject.owner_stamp();
        let turns = if failure {
            failure_script()
        } else {
            vec![text(FIRST), text(LAST)]
        };
        let mut session = case.open(cut, Script { turns }).await?;
        let Some(fields) = fields(&case, &session, member(SCRIPTED_TOOL), Some((&stamp, true)))?
        else {
            return Ok(unavailable("first-send plan injection"));
        };
        if !model_fixture(subject, &session.name).await? {
            return Ok(unavailable("model request observations"));
        }
        match subject.hold_next_model_step(&session.name).await {
            Ok(()) => {}
            Err(e) if e.message == crate::NO_MODEL_HOLD => {
                return Ok(unavailable("a held first reply for the crash trigger"))
            }
            Err(e) => return Err(e.message),
        }
        let receipt = send(
            &case,
            &mut session,
            Some(&fields),
            "Person's message before the crash.",
            json!({}),
        )
        .await?;
        let id = run_id(&case, &session, receipt, None).await?;
        await_held(subject, &session.name).await?;
        let trigger = async {
            let _ = subject.release_model_step(&session.name).await;
        };
        timeout(
            MANAGEMENT_TIMEOUT,
            driver.kill_at(handle, &point, Box::pin(trigger)),
        )
        .await
        .map_err(|_| format!("runner did not reach crash cut {cut}"))?
        .map_err(|e| e.to_string())?;
        let before = requests(subject, &session.name).await?;
        if failure {
            failed_requests(&before)?;
        } else {
            model_count(&before, 1, SCRIPTED_TOOL, true)
                .map_err(|why| format!("before {cut}: {why}"))?;
        }
        drop(session.route);
        let handle = driver.restart(&root).await.map_err(|e| e.to_string())?;
        let route = subject
            .session_route(handle.inner(), &session.name, &stamp)
            .await
            .map_err(|e| e.message)?;
        let finished = end(subject, &route, &id, states::COMPLETED).await?;
        final_text(&finished, if failure { FIRST } else { LAST })?;
        let after = requests(subject, &session.name).await?;
        if failure {
            if after != before {
                return Err(
                    "restart retried the extra request after its failure was stored".into(),
                );
            }
        } else {
            model_count(&after, 2, SCRIPTED_TOOL, true)
                .map_err(|why| format!("after {cut}: {why}"))?;
            ordered(&after[1], FIRST, REMINDER)?;
        }
        reminder_rows(&route, &id, 1).await?;
    }
    Ok(Ending::Passed)
}
