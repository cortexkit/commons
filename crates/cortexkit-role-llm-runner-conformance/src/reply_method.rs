//! Admission and served reply methods, including durable mid-run replay.

use cortexkit_role_llm_runner::{
    baseline::BaselineReply,
    capabilities as groups,
    display::DisplayEntry,
    errors,
    live::LiveEvent,
    ops,
    plan_view::PlanView,
    read::{ReadPage, ReadRequest},
    reply_method::{ReplyMethod, PLAN_REPLY_METHOD, PLAN_REPLY_METHOD_FIELD},
    rungs,
    send::SendReply,
    subscribe::{kinds, SubscribeFrom},
};
use serde_json::{json, Value};

use crate::{
    cases::{Case, Ending, Session},
    display::display_walk,
    drive::{call, decode, expect_code, expect_error, expect_ok, head, wait_run_end},
    live::{stream, Frame},
    session_change::{baseline, refresh},
    subject::{LlmRunnerSubject, Script, ScriptedPart, ScriptedTurn},
    RunnerRoute,
};

const PROMPT: &str = "Answer the question";

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let describe = case.checked_describe().await?;
    let declared = describe.declares(groups::REPLY_METHOD);
    let requires_absence = matches!(
        name,
        "reply_method_undeclared_refused" | "reply_method_read_undeclared_refused"
    );
    if requires_absence == declared {
        return Ok(Ending::Inapplicable(if declared {
            "runner declares reply_method".into()
        } else {
            "runner does not declare reply_method".into()
        }));
    }
    if name == "reply_method_mid_run_apply" {
        if describe.declares(groups::REFRESH_RELAUNCH) {
            return Ok(Ending::Inapplicable(
                "a refresh requiring host relaunch cannot apply mid-run".into(),
            ));
        }
        return mid_run(case).await;
    }

    let (answer, _) = case.mint.text("reply-method-answer");
    let session = case
        .open(
            "reply-method",
            Script {
                turns: vec![ScriptedTurn::new(vec![answer])],
            },
        )
        .await?;
    let send_id = case.mint.next("reply-method-send");
    let mut params = case.params(&session, PROMPT, &send_id, None);

    if name == "reply_method_read_undeclared_refused" {
        let label = "session.read with undeclared include_reply_method";
        let reply = call(
            &session.route,
            ops::SESSION_READ,
            json!({"include_reply_method": true}),
        )
        .await?;
        check_refusal(label, reply, "include_reply_method")?;
        return Ok(Ending::Passed);
    }

    let Some(plan) = params.get_mut("plan").and_then(Value::as_object_mut) else {
        return Ok(no_plan());
    };
    plan.remove(PLAN_REPLY_METHOD);
    let method = ReplyMethod::Say;
    if name != "reply_method_unstamped" {
        let value = if name == "reply_method_invalid_refused" {
            json!("future-method")
        } else {
            json!(method)
        };
        plan.insert(PLAN_REPLY_METHOD.into(), value);
    }
    let reply = call(&session.route, ops::SESSION_SEND, params).await?;
    if matches!(
        name,
        "reply_method_undeclared_refused" | "reply_method_invalid_refused"
    ) {
        check_refusal(
            "session.send with unsupported reply_method",
            reply,
            PLAN_REPLY_METHOD_FIELD,
        )?;
        let raw = expect_ok(
            "refused send baseline",
            call(&session.route, ops::SESSION_BASELINE, json!({})).await?,
        )?;
        if decode::<BaselineReply>("refused send baseline", raw)? != BaselineReply::not_yet() {
            return Err("a refused reply_method admitted the session".into());
        }
        return Ok(Ending::Passed);
    }

    let send = decode("session.send", expect_ok("session.send", reply)?)?;
    let run_id = wait_run_end(case.subject, &session.route, case.declared, None, &send)
        .await?
        .run_id;
    match name {
        "reply_method_display_stamp" | "reply_method_unstamped" => {
            let rows = display_walk(&session.route, None).await?;
            let expected = (name == "reply_method_display_stamp").then_some(method);
            check_rows(&rows, |_| expected)?;
        }
        "reply_method_run_started" => {
            let events = stream(&session.route, SubscribeFrom::Start).await?;
            if !events.iter().any(|frame| matches!(
                &frame.event,
                Some(LiveEvent::RunStarted(start)) if start.run_id == run_id && start.reply_method == Some(method)
            )) {
                return Err("run_started did not carry the starting plan's reply_method".into());
            }
        }
        "reply_method_plan_view" => {
            if plan_view(&session).await?.reply_method != Some(method) {
                return Err("plan_view did not carry the applied plan's reply_method".into());
            }
        }
        "reply_method_read_opt_in" => check_read(&session, method).await?,
        _ => return Err(format!("unknown reply_method case {name}")),
    }
    Ok(Ending::Passed)
}

fn no_plan() -> Ending {
    Ending::Inapplicable("adapter supplies no admission plan".into())
}

fn check_refusal(label: &str, reply: crate::route::Reply, field: &str) -> Result<(), String> {
    let error = expect_error(label, reply)?;
    expect_code(label, &error, errors::INVALID_PARAMS)?;
    if error.detail.as_ref().and_then(|d| d["field"].as_str()) != Some(field) {
        return Err(format!(
            "{label}: expected field {field}, got {:?}",
            error.detail
        ));
    }
    Ok(())
}

fn check_rows(
    rows: &[DisplayEntry],
    expected: impl Fn(&str) -> Option<ReplyMethod>,
) -> Result<(), String> {
    if !rows.iter().any(|entry| entry.row.role == "assistant") {
        return Err("no assistant display row to check".into());
    }
    for entry in rows {
        let want = if entry.row.role == "assistant" {
            expected(&entry.mid)
        } else {
            None
        };
        if entry.row.reply_method != want {
            return Err(format!(
                "display row {} ({}) has reply_method {:?}, expected {want:?}",
                entry.mid, entry.row.role, entry.row.reply_method
            ));
        }
    }
    Ok(())
}

async fn plan_view<R: RunnerRoute>(session: &Session<R>) -> Result<PlanView, String> {
    let reply = call(&session.route, ops::SESSION_PLAN_VIEW, json!({})).await?;
    decode("session.plan_view", expect_ok("session.plan_view", reply)?)
}

async fn check_read<R: RunnerRoute>(
    session: &Session<R>,
    method: ReplyMethod,
) -> Result<(), String> {
    let read = |request| async move {
        expect_ok(
            "session.read",
            call(
                &session.route,
                ops::SESSION_READ,
                crate::drive::request_params(&request),
            )
            .await?,
        )
    };
    let plain = read(ReadRequest::range(1)).await?;
    let mut opted = read(ReadRequest::range(1).with_include_reply_method(true)).await?;
    let page: ReadPage = decode("session.read opt-in", opted.clone())?;
    let entries = opted["messages"]
        .as_array_mut()
        .ok_or("read page has no messages array")?;
    let mut found = false;
    for (decoded, wire) in page.messages.iter().zip(entries) {
        let role = decoded
            .role
            .as_deref()
            .or_else(|| decoded.message["role"].as_str());
        let stamp = wire
            .as_object_mut()
            .ok_or("read entry is not an object")?
            .remove("reply_method");
        if role == Some("assistant") {
            found = true;
            if stamp != Some(json!(method)) {
                return Err("opted-in assistant read entry did not carry its reply_method".into());
            }
        } else if stamp.is_some() {
            return Err("opted-in non-assistant read entry carried a reply_method".into());
        }
    }
    if !found {
        return Err("opted-in read page has no assistant entry".into());
    }
    if plain != opted {
        return Err("reply_method opt-in changed more than the assistant entry's sidecar (or leaked to the plain read)".into());
    }
    Ok(())
}

async fn mid_run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
) -> Result<Ending, String> {
    let mut tool = case.mint.call("reply-method-held-tool");
    tool.hold = true;
    let mut second_tool = case.mint.call("reply-method-second-held-tool");
    second_tool.hold = true;
    let (first, first_marker) = case.mint.text("before-reply-method-apply");
    let (second, second_marker) = case.mint.text("after-reply-method-apply");
    let (tail, _) = case.mint.text("end-reply-method-apply");
    let session = case
        .open(
            "reply-method-mid-run",
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![first, ScriptedPart::ToolCall(tool.clone())]),
                    ScriptedTurn::new(vec![second, ScriptedPart::ToolCall(second_tool.clone())]),
                    ScriptedTurn::new(vec![tail]),
                ],
            },
        )
        .await?;
    let send_id = case.mint.next("reply-method-mid-run-send");
    let mut params = case.params(&session, PROMPT, &send_id, None);
    let Some(plan) = params.get_mut("plan").and_then(Value::as_object_mut) else {
        return Ok(no_plan());
    };
    let mut replacement = plan.clone();
    plan.insert(PLAN_REPLY_METHOD.into(), json!(ReplyMethod::Say));
    replacement.insert(PLAN_REPLY_METHOD.into(), json!(ReplyMethod::Text));
    let send: SendReply = decode(
        "session.send",
        expect_ok(
            "session.send",
            call(&session.route, ops::SESSION_SEND, params).await?,
        )?,
    )?;
    case.subject
        .await_tool_call(&tool.arguments)
        .await
        .map_err(|e| e.to_string())?;

    let accepted = async {
        let before = baseline(&session.route).await?;
        if !before.declares(groups::session::MID_RUN_APPLY) {
            return Ok::<_, String>(Err("session does not declare mid_run_apply"));
        }
        if !before.rungs.as_ref().is_some_and(|rungs| {
            rungs
                .system_text
                .iter()
                .any(|rung| rung == rungs::IMMEDIATELY)
        }) {
            return Ok(Err(
                "the session offers no immediately rung for system text",
            ));
        }
        let generation = before.accepted_generation + 1;
        expect_ok(
            "session.refresh during the first step",
            refresh(&session.route, &replacement, rungs::IMMEDIATELY, generation).await?,
        )?;
        let pending = baseline(&session.route).await?;
        if pending.pending.as_ref().map(|plan| plan.generation) != Some(generation)
            || pending.applied_generation != before.applied_generation
        {
            return Err(
                "reply_method refresh did not stay pending while the first step was held".into(),
            );
        }
        let rows = display_walk(&session.route, None).await?;
        check_rows(&rows, |_| Some(ReplyMethod::Say))?;
        let first = assistant_mid(&rows, &first_marker)?;
        Ok(Ok((generation, first.to_owned())))
    }
    .await;

    case.subject
        .release_tool_call(&tool.arguments)
        .await
        .map_err(|e| e.to_string())?;
    // Holding the tool keeps step two current after its message has a stored
    // mid. A subscription without live_ids may not see words before storage.
    case.subject
        .await_tool_call(&second_tool.arguments)
        .await
        .map_err(|e| e.to_string())?;
    let replay = if let Ok(Ok((generation, _))) = &accepted {
        async {
            // A tool result may leave the provider's cached request prefix
            // intact. Check ordering only if the change applied by step two.
            if baseline(&session.route).await?.applied_generation != *generation {
                return Ok(false);
            }
            check_display_replay(&session.route, &second_marker).await?;
            Ok::<_, String>(true)
        }
        .await
    } else {
        Ok(false)
    };
    case.subject
        .release_tool_call(&second_tool.arguments)
        .await
        .map_err(|e| e.to_string())?;
    let (generation, first_mid) = match accepted? {
        Ok(data) => data,
        Err(reason) => return Ok(Ending::Inapplicable(reason.into())),
    };
    if !replay? {
        return Ok(Ending::Inapplicable(
            "no mid-run apply at the held-tool boundary; the adapter did not establish a riding point".into(),
        ));
    }

    let run_id = wait_run_end(case.subject, &session.route, case.declared, None, &send)
        .await?
        .run_id;
    if baseline(&session.route).await?.applied_generation != generation {
        return Err("applied reply_method generation changed before the run ended".into());
    }
    let rows = display_walk(&session.route, None).await?;
    let second_mid = assistant_mid(&rows, &second_marker)?;
    if assistant_mid(&rows, &first_marker)? != first_mid || first_mid == second_mid {
        return Err(
            "the second step did not start a new message or rewrote the first step's mid".into(),
        );
    }
    check_rows(&rows, |mid| {
        Some(if mid == first_mid {
            ReplyMethod::Say
        } else {
            ReplyMethod::Text
        })
    })?;
    let latest = head(&session.route).await?;
    if latest
        .last_run_state
        .as_ref()
        .map(|last| last.run_id.as_str())
        != Some(run_id.as_str())
        || latest.last_run_reply_method != Some(ReplyMethod::Text)
    {
        return Err("session.head did not carry the newest step's reply_method".into());
    }
    let frames = stream(&session.route, SubscribeFrom::Start).await?;
    let change = change_index(&frames)?;
    let second = frames
        .iter()
        .position(|frame| {
            matches!(
                &frame.event,
                Some(LiveEvent::MessageStarted(message)) if message.mid == second_mid
            )
        })
        .ok_or("second step's stored boundary is missing from replay")?;
    let first = frames
        .iter()
        .position(|frame| {
            matches!(
                &frame.event,
                Some(LiveEvent::MessageFinished(message)) if message.mid == first_mid
            )
        })
        .ok_or("first step's stored boundary is missing from replay")?;
    if !(first < change && change < second) {
        return Err(
            "reply_method_changed was not replayed between the first and second steps".into(),
        );
    }
    Ok(Ending::Passed)
}

async fn check_display_replay<R: RunnerRoute>(route: &R, marker: &str) -> Result<(), String> {
    let frames = stream(route, SubscribeFrom::Start).await?;
    let change = change_index(&frames)?;
    let second = frames
        .iter()
        .position(|frame| {
            matches!(
                &frame.event,
                Some(LiveEvent::TextDelta(delta)) if delta.delta.contains(marker)
            )
        })
        .ok_or("held second step did not replay its text")?;
    let display = frames[..=second]
        .iter()
        .position(|frame| frame.frame.kind == kinds::DISPLAY)
        .unwrap_or(second);
    if change >= display {
        return Err("reply_method_changed followed the replayed second-step display frames".into());
    }
    Ok(())
}

fn assistant_mid<'a>(rows: &'a [DisplayEntry], marker: &str) -> Result<&'a str, String> {
    rows.iter()
        .find(|entry| entry.row.role == "assistant" && entry.row.text.contains(marker))
        .map(|entry| entry.mid.as_str())
        .ok_or_else(|| format!("no assistant display row contains {marker:?}"))
}

fn change_index(frames: &[Frame]) -> Result<usize, String> {
    let mut changes = frames
        .iter()
        .enumerate()
        .filter(|(_, frame)| matches!(&frame.event, Some(LiveEvent::ReplyMethodChanged(_))));
    let (index, frame) = changes
        .next()
        .ok_or("reply_method_changed is missing from durable replay")?;
    if changes.next().is_some() {
        return Err("more than one reply_method_changed in a run with one apply".into());
    }
    if frame.frame.kind != kinds::CONTROL
        || !matches!(&frame.event, Some(LiveEvent::ReplyMethodChanged(change)) if change.reply_method == Some(ReplyMethod::Text))
    {
        return Err(
            "reply_method_changed did not carry the applied reply method on the control lane"
                .into(),
        );
    }
    Ok(index)
}
