//! The `call_outcomes` cases in `cortexkit-role-llm-runner` CONTRACT §4.7.2:
//! finish facts are readable even while a sibling call is still running.

use std::path::Path;

use cortexkit_role_harness::CrashDriver;
use cortexkit_role_llm_runner::{
    capabilities as groups,
    describe::RoleDescribe,
    history::{HistoryForm, HistoryRequest},
    live::{tool_outcomes, LiveEvent, ToolFinished},
    ops,
    read::ReadRequest,
    send::SendReply,
    subscribe::SubscribeFrom,
};
use serde_json::Value;

use crate::{
    cases::{Case, Ending, Session},
    drive::{call, decode, expect_ok, head, result_marker, send_params, MAX_POLLS},
    subject::{Capability, LlmRunnerSubject, Script, ScriptedPart, ScriptedToolCall, ScriptedTurn},
    RunnerRoute,
};

pub(crate) const RESTART: &str = "call_outcomes_survives_restart";
const MEMBERS: &str = "call_outcomes_members_and_order";
const STABLE: &str = "call_outcomes_nothing_else_moves";
const RETAINED: &str = "call_outcomes_never_withdrawn";
const UNDECLARED: &str = "runner does not declare call_outcomes";
const FACTS: [&str; 3] = ["finished_at", "outcome", "output_bytes"];

#[derive(Clone, Copy)]
struct Surfaces {
    read: bool,
    display: bool,
    live: bool,
    transcript: bool,
}

impl Surfaces {
    fn of(describe: &RoleDescribe) -> Self {
        Self {
            read: describe.declares(groups::READ_DISPLAY_FACTS),
            display: describe.declares(groups::HISTORY_DISPLAY),
            live: describe.declares(groups::LIVE_EVENTS),
            transcript: describe.declares(groups::TRANSCRIPT_READS),
        }
    }

    async fn raw<R: RunnerRoute>(self, route: &R, facts: bool) -> Result<Value, String> {
        if self.read || self.transcript {
            let request = ReadRequest::range(1)
                .with_limit(10)
                .with_include_display_facts(facts);
            page(route, ops::SESSION_READ, &request).await
        } else {
            page(
                route,
                ops::SESSION_HISTORY,
                &HistoryRequest::newest().with_limit(10),
            )
            .await
        }
    }

    async fn shown<R: RunnerRoute>(self, route: &R) -> Result<Option<Value>, String> {
        if !self.display {
            return Ok(None);
        }
        let request = HistoryRequest::newest()
            .with_limit(10)
            .with_form(HistoryForm::Display);
        page(route, ops::SESSION_HISTORY, &request).await.map(Some)
    }
}

async fn page<R: RunnerRoute>(
    route: &R,
    op: &str,
    request: &impl serde::Serialize,
) -> Result<Value, String> {
    let reply = expect_ok(
        op,
        call(
            route,
            op,
            serde_json::to_value(request).expect("request serializes"),
        )
        .await?,
    )?;
    if reply.get("next_from_ordinal").is_some()
        || reply.get("older").is_some()
        || reply.get("newer").is_some()
    {
        return Err(format!("{op} did not return the full scripted transcript"));
    }
    entries(&reply)?;
    Ok(reply)
}

fn entries(page: &Value) -> Result<&[Value], String> {
    page["messages"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "the page has no messages array".into())
}

#[derive(Debug, PartialEq, Eq)]
struct Facts {
    finished_at: u64,
    outcome: String,
    output_bytes: u64,
}

fn facts(value: &Value) -> Option<Facts> {
    Some(Facts {
        finished_at: value["finished_at"].as_u64()?,
        outcome: value["outcome"].as_str()?.into(),
        output_bytes: value["output_bytes"].as_u64()?,
    })
}

fn holder<'a>(page: &'a Value, mid: &str) -> Result<&'a Value, String> {
    entries(page)?
        .iter()
        .find(|row| row["mid"] == mid)
        .ok_or_else(|| format!("page does not hold call message {mid}"))
}

fn call_item<'a>(page: &'a Value, display: bool, mid: &str, id: &str) -> Result<&'a Value, String> {
    let row = holder(page, mid)?;
    let (items, surface) = if display {
        (&row["row"]["parts"], "display tool_call")
    } else {
        (&row["tool_times"], "read tool_times")
    };
    let mut matching = items
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["tool_call_id"] == id && (!display || item["type"] == "tool_call"));
    let item = matching
        .next()
        .ok_or_else(|| format!("{surface} has no item for call {id}"))?;
    if matching.next().is_some() {
        return Err(format!("{surface} repeats call {id}"));
    }
    Ok(item)
}

fn check_absent(item: &Value, members: &[&str], label: &str) -> Result<(), String> {
    if let Some(member) = members.iter().find(|member| item.get(**member).is_some()) {
        return Err(format!("{label} unexpectedly serves {member}"));
    }
    Ok(())
}

fn result_exists(page: &Value, tool: &ScriptedToolCall, mid: &str) -> Result<bool, String> {
    let marker = result_marker(tool);
    Ok(entries(page)?.iter().any(|entry| {
        // A runner can cut the result before storing it. The call id can still
        // identify the result after that cut removes the scripted marker.
        let body = entry["message"].to_string();
        entry["mid"] != mid && (body.contains(&marker) || body.contains(&tool.tool_call_id))
    }))
}

fn display_result<'a>(page: &'a Value, id: &str) -> Option<&'a Value> {
    page["messages"]
        .as_array()?
        .iter()
        .flat_map(|row| row["row"]["parts"].as_array().into_iter().flatten())
        .find(|part| part["type"] == "tool_result" && part["tool_call_id"] == id)
}

struct Batch<R> {
    session: Session<R>,
    first: ScriptedToolCall,
    second: ScriptedToolCall,
    followup: String,
}

async fn start<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
) -> Result<Batch<S::Route>, String> {
    let mut first = case.mint.call(&case.mint.next("first"));
    let mut second = case.mint.call(&case.mint.next("second"));
    first.hold = true;
    second.hold = true;
    let (text, followup) = case.mint.text("after-call-outcomes");
    let session = case
        .open(
            "display-call-outcomes",
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![
                        ScriptedPart::ToolCall(first.clone()),
                        ScriptedPart::ToolCall(second.clone()),
                    ]),
                    ScriptedTurn::new(vec![text]),
                ],
            },
        )
        .await?;
    send(case, &session).await?;
    Ok(Batch {
        session,
        first,
        second,
        followup,
    })
}

async fn send<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
) -> Result<SendReply, String> {
    decode(
        "session.send",
        expect_ok(
            "session.send",
            call(
                &session.route,
                ops::SESSION_SEND,
                send_params(
                    case.subject,
                    &session.name,
                    true,
                    &case.mint.next("prompt"),
                    &case.mint.next("send"),
                    None,
                ),
            )
            .await?,
        )?,
    )
}

async fn first_event<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    batch: &Batch<S::Route>,
) -> Result<ToolFinished, String> {
    for _ in 0..MAX_POLLS {
        for frame in crate::live::stream(&batch.session.route, SubscribeFrom::Start).await? {
            if let Some(LiveEvent::ToolFinished(event)) = frame.event {
                if event.tool_call_id == batch.first.tool_call_id {
                    return Ok(event);
                }
            }
        }
        case.subject.pause().await;
    }
    Err("no tool_finished for the first call while the second remained held".into())
}

fn same_snapshot(before: &Value, after: &Value) -> Result<(), String> {
    if before["history_version"].as_u64().is_none()
        || before["history_version"] != after["history_version"]
    {
        return Err("history_version changed when only call display facts changed".into());
    }
    let rows = entries(before)?;
    let later = entries(after)?;
    if rows.len() != later.len() {
        return Err("the number of stored messages changed while the second call was held".into());
    }
    for (old, new) in rows.iter().zip(later) {
        for field in ["mid", "ordinal", "message", "digest", "part_digests"] {
            if old.get(field) != new.get(field) {
                return Err(format!(
                    "{field} changed when only call display facts changed"
                ));
            }
        }
    }
    Ok(())
}

struct Recorded {
    mid: String,
    first: Facts,
}

fn displayed_calls<'a>(
    surfaces: Surfaces,
    raw: &'a Value,
    display: Option<&'a Value>,
    mid: &str,
    id: &str,
) -> Result<Vec<(&'static str, &'a Value)>, String> {
    let mut items = Vec::new();
    if surfaces.read {
        items.push(("session.read", call_item(raw, false, mid, id)?));
    }
    if let Some(page) = display {
        items.push(("display history", call_item(page, true, mid, id)?));
    }
    Ok(items)
}

async fn observe<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    batch: &Batch<S::Route>,
    surfaces: Surfaces,
    name: &str,
) -> Result<Recorded, String> {
    let route = &batch.session.route;
    for tool in [&batch.first, &batch.second] {
        case.subject
            .await_tool_call(&tool.arguments)
            .await
            .map_err(|e| e.to_string())?;
    }
    let before = surfaces.raw(route, surfaces.read).await?;
    let mid = entries(&before)?
        .iter()
        .find(|row| {
            let body = row["message"].to_string();
            [&batch.first, &batch.second]
                .iter()
                .all(|tool| body.contains(&tool.tool_call_id))
        })
        .and_then(|row| row["mid"].as_str())
        .ok_or("no stored step holds both scripted calls")?;
    if name == MEMBERS {
        let shown = surfaces.shown(route).await?;
        for tool in [&batch.first, &batch.second] {
            for (surface, item) in
                displayed_calls(surfaces, &before, shown.as_ref(), mid, &tool.tool_call_id)?
            {
                check_absent(item, &FACTS, &format!("running call on {surface}"))?;
            }
        }
    }
    let before_head = if name == STABLE {
        Some(head(route).await?)
    } else {
        None
    };
    case.subject
        .release_tool_call(&batch.first.arguments)
        .await
        .map_err(|e| e.to_string())?;

    let expected = if surfaces.live {
        let event = first_event(case, batch).await?;
        if event.mid != mid || event.outcome != tool_outcomes::OK {
            return Err(format!(
                "unexpected tool_finished for the scripted successful call: {event:?}"
            ));
        }
        Some(Facts {
            finished_at: event
                .finished_at
                .ok_or("tool_finished did not carry finished_at")?,
            outcome: event.outcome,
            output_bytes: event.output_bytes,
        })
    } else {
        None
    };
    for _ in 0..MAX_POLLS {
        // After tool_finished, inspect the very first reply rather than polling
        // until a late write makes the runner appear to have recorded it first.
        let after = surfaces.raw(route, surfaces.read).await?;
        let shown = surfaces.shown(route).await?;
        let first = displayed_calls(
            surfaces,
            &after,
            shown.as_ref(),
            mid,
            &batch.first.tool_call_id,
        )?;
        if expected.is_none() && first.iter().all(|(_, item)| facts(item).is_none()) {
            case.subject.pause().await;
            continue;
        }
        if let Some(before_head) = before_head {
            same_snapshot(&before, &after)?;
            let after_head = head(route).await?;
            if before_head.history_version != after_head.history_version {
                return Err(
                    "session.head history_version changed when only call display facts changed"
                        .into(),
                );
            }
            if after_head.updated_at.is_none() || after_head.updated_at < before_head.updated_at {
                return Err("session.head updated_at disappeared or went backwards".into());
            }
        }
        let observed = expected
            .or_else(|| first.first().and_then(|(_, item)| facts(item)))
            .ok_or("the first call has no recorded outcome")?;
        if name != STABLE {
            for (surface, item) in first {
                let actual = facts(item);
                if actual.as_ref() != Some(&observed) {
                    return Err(format!("first call on {surface} before results: expected {observed:?}, got {actual:?}"));
                }
            }
        }
        if name == MEMBERS {
            for (surface, item) in displayed_calls(
                surfaces,
                &after,
                shown.as_ref(),
                mid,
                &batch.second.tool_call_id,
            )? {
                check_absent(item, &FACTS, &format!("second call on {surface}"))?;
            }
            for tool in [&batch.first, &batch.second] {
                if result_exists(&after, tool, mid)?
                    || shown
                        .as_ref()
                        .and_then(|page| display_result(page, &tool.tool_call_id))
                        .is_some()
                {
                    return Err(
                        "a result entry already exists while the second call is held".into(),
                    );
                }
            }
            if observed.outcome != tool_outcomes::OK {
                return Err("the successful scripted call was not recorded as ok".into());
            }
        }
        return Ok(Recorded {
            mid: mid.into(),
            first: observed,
        });
    }
    Err("no completed-call facts became readable while the second call remained held".into())
}

async fn check_retained<R: RunnerRoute>(
    route: &R,
    surfaces: Surfaces,
    tool: &ScriptedToolCall,
    recorded: &Recorded,
) -> Result<(), String> {
    let raw = surfaces.raw(route, surfaces.read).await?;
    let shown = surfaces.shown(route).await?;
    for (surface, item) in displayed_calls(
        surfaces,
        &raw,
        shown.as_ref(),
        &recorded.mid,
        &tool.tool_call_id,
    )? {
        if facts(item).as_ref() != Some(&recorded.first) {
            return Err(format!("the first call's finish facts changed or disappeared on {surface} after the batch ended"));
        }
    }
    if let Some(shown) = shown {
        let result = display_result(&shown, &tool.tool_call_id)
            .ok_or("display history has no result for the first call")?;
        if result["content"].as_str().map(|text| text.len() as u64)
            != Some(recorded.first.output_bytes)
        {
            return Err(
                "the first call's output_bytes differs from its recorded result content".into(),
            );
        }
    } else if !result_exists(&raw, tool, &recorded.mid)? {
        return Err("the first call's result is missing after the batch ended".into());
    }
    Ok(())
}

async fn run_batch<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    surfaces: Surfaces,
    name: &str,
) -> Result<(Batch<S::Route>, Recorded), String> {
    let batch = start(case).await?;
    let checked = observe(case, &batch, surfaces, name).await;
    if checked.is_err() {
        let _ = case.subject.release_tool_call(&batch.first.arguments).await;
    }
    let released = case
        .subject
        .release_tool_call(&batch.second.arguments)
        .await;
    let recorded = checked?;
    released.map_err(|e| e.to_string())?;
    if matches!(name, RETAINED | RESTART) {
        let mut done = false;
        for _ in 0..MAX_POLLS {
            let raw = surfaces.raw(&batch.session.route, false).await?;
            if entries(&raw)?
                .iter()
                .any(|row| row["message"].to_string().contains(&batch.followup))
            {
                done = true;
                break;
            }
            case.subject.pause().await;
        }
        if !done {
            return Err("the model did not continue after both scripted calls ended".into());
        }
        check_retained(&batch.session.route, surfaces, &batch.first, &recorded).await?;
    }
    Ok((batch, recorded))
}

async fn undeclared<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    surfaces: Surfaces,
) -> Result<(), String> {
    let tool = case.mint.call(&case.mint.next("no-call-outcomes"));
    let mut session = case
        .open(
            "display-no-call-outcomes",
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![ScriptedPart::ToolCall(tool.clone())]),
                    ScriptedTurn::new(vec![case.mint.text("after-undeclared-call").0]),
                ],
            },
        )
        .await?;
    case.run_prompt(&mut session, &case.mint.next("prompt"))
        .await?;
    let raw = surfaces.raw(&session.route, surfaces.read).await?;
    let shown = surfaces.shown(&session.route).await?;
    let mid = entries(&raw)?
        .iter()
        .find(|row| row["message"].to_string().contains(&tool.tool_call_id))
        .and_then(|row| row["mid"].as_str())
        .ok_or("the scripted call is not in the transcript")?;
    for (surface, item) in displayed_calls(surfaces, &raw, shown.as_ref(), mid, &tool.tool_call_id)?
    {
        check_absent(
            item,
            &FACTS[1..],
            &format!("a runner without call_outcomes on {surface}"),
        )?;
    }
    Ok(())
}

fn unavailable<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    surfaces: Surfaces,
    name: &str,
) -> Option<Ending> {
    if !case.subject.host_runs_step_tool_calls_concurrently() {
        return Some(Ending::Inapplicable(
            "the host dispatches a step's tool calls one at a time".into(),
        ));
    }
    if name == STABLE && !surfaces.transcript {
        return Some(Ending::Inapplicable(
            "transcript_reads is not declared, so the case cannot compare session.head.updated_at"
                .into(),
        ));
    }
    let mut required = vec![Capability::Queue, Capability::HoldToolCalls];
    if surfaces.live {
        required.push(Capability::Streaming);
    }
    let missing: Vec<_> = required
        .into_iter()
        .filter(|c| !case.declared.contains(c))
        .collect();
    if missing.is_empty() {
        None
    } else {
        Some(Ending::Skipped {
            missing,
            reason: "the adapter must send a turn, hold two calls and observe their finishes"
                .into(),
        })
    }
}

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let describe = case.checked_describe().await?;
    let surfaces = Surfaces::of(&describe);
    if !describe.declares(groups::CALL_OUTCOMES) {
        if name == MEMBERS
            && (surfaces.read || surfaces.display)
            && case.declared.contains(&Capability::Queue)
            && (surfaces.transcript || case.declared.contains(&Capability::RunOps))
        {
            undeclared(case, surfaces).await?;
        }
        return Ok(Ending::Inapplicable(UNDECLARED.into()));
    }
    if let Some(ending) = unavailable(case, surfaces, name) {
        return Ok(ending);
    }
    match name {
        MEMBERS | STABLE | RETAINED => run_batch(case, surfaces, name)
            .await
            .map(|_| Ending::Passed),
        RESTART => Ok(Ending::Inapplicable(
            "restarting requires a dedicated runner state root".into(),
        )),
        other => Err(format!("unknown call_outcomes case {other}")),
    }
}

/// Use a dedicated runner so replay is checked without restarting other cases' sessions.
pub(crate) async fn restart<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    driver: &mut CrashDriver<'_, S>,
    work_dir: &Path,
) -> Result<Ending, String> {
    let describe = case.checked_describe().await?;
    if !describe.declares(groups::CALL_OUTCOMES) {
        return Ok(Ending::Inapplicable(UNDECLARED.into()));
    }
    let surfaces = Surfaces::of(&describe);
    if let Some(ending) = unavailable(case, surfaces, RESTART) {
        return Ok(ending);
    }
    let root = work_dir.join(RESTART);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let handle = driver.spawn(&root).await.map_err(|e| e.to_string())?;
    let (batch, recorded) = run_batch(
        &Case {
            handle: &handle,
            ..*case
        },
        surfaces,
        RESTART,
    )
    .await?;
    let session = batch.session.name;
    drop(batch.session.route);
    drop(handle);
    let handle = case
        .subject
        .restart(&root)
        .await
        .map_err(|e| e.to_string())?;
    let route = case
        .subject
        .session_route(&handle, &session, &case.subject.owner_stamp())
        .await
        .map_err(|e| e.to_string())?;
    check_retained(&route, surfaces, &batch.first, &recorded)
        .await
        .map_err(|e| format!("after runner restart: {e}"))?;
    Ok(Ending::Passed)
}
