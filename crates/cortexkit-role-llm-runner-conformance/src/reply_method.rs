//! Admission and served reply methods, including durable mid-run replay.
//!
//! The end-of-turn word is stamped and served the same way as the method, so
//! [`Stamp`] names the member that the shared checks look at.

use cortexkit_role_llm_runner::{
    baseline::BaselineReply,
    capabilities as groups,
    describe::RoleDescribe,
    display::DisplayEntry,
    errors,
    live::{LiveEvent, RunStarted},
    ops,
    plan_view::PlanView,
    read::{fields, HeadMeta, ReadPage, ReadRequest},
    reply_method::{ReplyMethod, PLAN_REPLY_METHOD, PLAN_REPLY_METHOD_FIELD},
    send::SendReply,
    subscribe::{kinds, SubscribeFrom},
    turn_end_word::PLAN_TURN_END_WORD,
};
use serde_json::{json, Value};

use crate::{
    cases::{Case, Ending, Session},
    display::display_walk,
    drive::{call, decode, expect_code, expect_error, expect_ok, head, wait_run_end},
    head_at_cursor::{no_immediate_apply, refresh_while_held},
    live::{stream, Frame},
    session_change::baseline,
    subject::{LlmRunnerSubject, Script, ScriptedPart, ScriptedTurn},
    RunnerRoute,
};

pub(crate) const PROMPT: &str = "Answer the question";

/// A plan member that a runner stores with each assistant message and serves
/// again under the same name.
#[derive(Clone, Copy)]
pub(crate) enum Stamp {
    ReplyMethod,
    TurnEndWord,
}

/// In the values below `None` is an absent member, and `Some(Value::Null)` is
/// one served as `null`.
impl Stamp {
    fn member(self) -> &'static str {
        match self {
            Self::ReplyMethod => PLAN_REPLY_METHOD,
            Self::TurnEndWord => PLAN_TURN_END_WORD,
        }
    }

    /// The read request's opt-in, and the field that a refusal names.
    fn opt_in(self) -> &'static str {
        match self {
            Self::ReplyMethod => fields::INCLUDE_REPLY_METHOD,
            Self::TurnEndWord => fields::INCLUDE_TURN_END_WORD,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::ReplyMethod => "reply-method",
            Self::TurnEndWord => "turn-end-stamp",
        }
    }

    fn of_row(self, entry: &DisplayEntry) -> Option<Value> {
        match self {
            Self::ReplyMethod => entry.row.reply_method.map(|method| json!(method)),
            Self::TurnEndWord => entry.row.turn_end_word.as_ref().map(|word| json!(word)),
        }
    }

    fn of_run_started(self, start: &RunStarted) -> Option<Value> {
        match self {
            Self::ReplyMethod => start.reply_method.map(|method| json!(method)),
            Self::TurnEndWord => start.turn_end_word.as_ref().map(|word| json!(word)),
        }
    }

    /// What the head says is in force after the latest run.
    fn of_head(self, head: &HeadMeta) -> Option<Value> {
        match self {
            Self::ReplyMethod => head.last_run_reply_method.map(|method| json!(method)),
            Self::TurnEndWord => head
                .plan_reply
                .as_ref()
                .and_then(|reply| reply.turn_end_word.as_ref())
                .map(|word| json!(word)),
        }
    }

    /// The new value when `event` says that this member changed.
    fn of_change(self, event: &LiveEvent) -> Option<Value> {
        match (self, event) {
            (Self::ReplyMethod, LiveEvent::ReplyMethodChanged(change)) => {
                Some(json!(change.reply_method))
            }
            (Self::TurnEndWord, LiveEvent::TurnEndWordChanged(change)) => {
                Some(json!(change.turn_end_word))
            }
            _ => None,
        }
    }
}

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
    if matches!(
        name,
        "reply_method_mid_run_apply" | "reply_method_head_at_cursor"
    ) {
        if let Some(ending) = needs_relaunch(&describe) {
            return Ok(ending);
        }
        if name == "reply_method_head_at_cursor" {
            return crate::head_at_cursor::run(case, crate::head_at_cursor::Field::ReplyMethod)
                .await;
        }
        return mid_run(
            case,
            Stamp::ReplyMethod,
            [json!(ReplyMethod::Say), json!(ReplyMethod::Text)],
        )
        .await;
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
        return check_read_refused(&session, Stamp::ReplyMethod).await;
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
            check_rows(Stamp::ReplyMethod, &rows, |_| {
                expected.map(|method| json!(method))
            })?;
        }
        "reply_method_run_started" => {
            check_run_started(&session, &run_id, Stamp::ReplyMethod, &json!(method)).await?;
        }
        "reply_method_plan_view" => {
            if plan_view(&session).await?.reply_method != Some(method) {
                return Err("plan_view did not carry the applied plan's reply_method".into());
            }
        }
        "reply_method_read_opt_in" => {
            check_read(&session, Stamp::ReplyMethod, |_| json!(method)).await?;
        }
        _ => return Err(format!("unknown reply_method case {name}")),
    }
    Ok(Ending::Passed)
}

pub(crate) fn no_plan() -> Ending {
    Ending::Inapplicable("adapter supplies no admission plan".into())
}

/// Why a case with a mid-run apply can't run on a runner that starts its host
/// again for a refresh.
pub(crate) fn needs_relaunch(describe: &RoleDescribe) -> Option<Ending> {
    describe.declares(groups::REFRESH_RELAUNCH).then(|| {
        Ending::Inapplicable("a refresh requiring host relaunch cannot apply mid-run".into())
    })
}

pub(crate) async fn check_read_refused<R: RunnerRoute>(
    session: &Session<R>,
    stamp: Stamp,
) -> Result<Ending, String> {
    let field = stamp.opt_in();
    let reply = call(&session.route, ops::SESSION_READ, json!({field: true})).await?;
    check_refusal(
        &format!("session.read with undeclared {field}"),
        reply,
        field,
    )?;
    Ok(Ending::Passed)
}

pub(crate) async fn check_run_started<R: RunnerRoute>(
    session: &Session<R>,
    run_id: &str,
    stamp: Stamp,
    expected: &Value,
) -> Result<(), String> {
    let events = stream(&session.route, SubscribeFrom::Start).await?;
    if events.iter().any(|frame| {
        matches!(
            &frame.event,
            Some(LiveEvent::RunStarted(start))
                if start.run_id == run_id && stamp.of_run_started(start).as_ref() == Some(expected)
        )
    }) {
        return Ok(());
    }
    Err(format!(
        "run_started did not carry the starting plan's {}: expected {expected}",
        stamp.member()
    ))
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

pub(crate) fn check_rows(
    stamp: Stamp,
    rows: &[DisplayEntry],
    expected: impl Fn(&str) -> Option<Value>,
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
        let served = stamp.of_row(entry);
        if served != want {
            return Err(format!(
                "display row {} ({}) has {} {served:?}, expected {want:?}",
                entry.mid,
                entry.row.role,
                stamp.member()
            ));
        }
    }
    Ok(())
}

async fn plan_view<R: RunnerRoute>(session: &Session<R>) -> Result<PlanView, String> {
    let reply = call(&session.route, ops::SESSION_PLAN_VIEW, json!({})).await?;
    decode("session.plan_view", expect_ok("session.plan_view", reply)?)
}

/// Check the opted-in read, and that it differs from the plain read only by
/// the stamps. `expected` gives the value for the assistant entry with that
/// message id (`mid`). Returns the message ids of the assistant entries, in
/// order.
pub(crate) async fn check_read<R: RunnerRoute>(
    session: &Session<R>,
    stamp: Stamp,
    expected: impl Fn(&str) -> Value,
) -> Result<Vec<String>, String> {
    let read = |request| async move {
        expect_ok(
            "session.read",
            call(&session.route, ops::SESSION_READ, request).await?,
        )
    };
    let member = stamp.member();
    let request = crate::drive::request_params(&ReadRequest::range(1));
    let mut opting_in = request.clone();
    opting_in[stamp.opt_in()] = json!(true);
    let plain = read(request).await?;
    let mut opted = read(opting_in).await?;
    let page: ReadPage = decode("session.read opt-in", opted.clone())?;
    let entries = opted["messages"]
        .as_array_mut()
        .ok_or("read page has no messages array")?;
    let mut assistant = Vec::new();
    for (decoded, wire) in page.messages.iter().zip(entries) {
        let role = decoded
            .role
            .as_deref()
            .or_else(|| decoded.message["role"].as_str());
        let served = wire
            .as_object_mut()
            .ok_or("read entry is not an object")?
            .remove(member);
        if role == Some("assistant") {
            let want = expected(&decoded.mid);
            if served.as_ref() != Some(&want) {
                return Err(format!(
                    "opted-in assistant read entry did not carry its {member} {want}: got {}",
                    served.map_or("no member".into(), |value| value.to_string())
                ));
            }
            assistant.push(decoded.mid.clone());
        } else if served.is_some() {
            return Err(format!(
                "opted-in non-assistant read entry carried a {member}"
            ));
        }
    }
    if assistant.is_empty() {
        return Err("opted-in read page has no assistant entry".into());
    }
    if plain != opted {
        return Err(format!("{member} opt-in changed more than the assistant entry's sidecar (or leaked to the plain read)"));
    }
    Ok(assistant)
}

/// A refresh applies between two steps of one run. The run starts under a plan
/// whose member is `before`, and the refreshed plan has `after`.
pub(crate) async fn mid_run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    stamp: Stamp,
    [before_apply, after_apply]: [Value; 2],
) -> Result<Ending, String> {
    let (member, label) = (stamp.member(), stamp.label());
    let mut tool = case.mint.call(&format!("{label}-held-tool"));
    tool.hold = true;
    let mut second_tool = case.mint.call(&format!("{label}-second-held-tool"));
    second_tool.hold = true;
    let (first, first_marker) = case.mint.text(&format!("before-{label}-apply"));
    let (second, second_marker) = case.mint.text(&format!("after-{label}-apply"));
    let (tail, _) = case.mint.text(&format!("end-{label}-apply"));
    let session = case
        .open(
            &format!("{label}-mid-run"),
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![first, ScriptedPart::ToolCall(tool.clone())]),
                    ScriptedTurn::new(vec![second, ScriptedPart::ToolCall(second_tool.clone())]),
                    ScriptedTurn::new(vec![tail]),
                ],
            },
        )
        .await?;
    let send_id = case.mint.next(&format!("{label}-mid-run-send"));
    let mut params = case.params(&session, PROMPT, &send_id, None);
    let Some(plan) = params.get_mut("plan").and_then(Value::as_object_mut) else {
        return Ok(no_plan());
    };
    let mut replacement = plan.clone();
    plan.insert(member.into(), before_apply.clone());
    replacement.insert(member.into(), after_apply.clone());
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
        if let Some(reason) = no_immediate_apply(&before) {
            return Ok::<_, String>(Err(reason));
        }
        let generation = refresh_while_held(&session.route, &replacement, &before).await?;
        let rows = display_walk(&session.route, None).await?;
        check_rows(stamp, &rows, |_| Some(before_apply.clone()))?;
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
            check_display_replay(&session.route, stamp, &after_apply, &second_marker).await?;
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
        return Err(format!(
            "applied {member} generation changed before the run ended"
        ));
    }
    let rows = display_walk(&session.route, None).await?;
    let second_mid = assistant_mid(&rows, &second_marker)?;
    if assistant_mid(&rows, &first_marker)? != first_mid || first_mid == second_mid {
        return Err(
            "the second step did not start a new message or rewrote the first step's mid".into(),
        );
    }
    check_rows(stamp, &rows, |mid| {
        Some(if mid == first_mid {
            before_apply.clone()
        } else {
            after_apply.clone()
        })
    })?;
    let latest = head(&session.route).await?;
    if latest
        .last_run_state
        .as_ref()
        .map(|last| last.run_id.as_str())
        != Some(run_id.as_str())
        || stamp.of_head(&latest).as_ref() != Some(&after_apply)
    {
        return Err(format!(
            "session.head did not carry the applied {member} for the run"
        ));
    }
    let frames = stream(&session.route, SubscribeFrom::Start).await?;
    let change = change_index(&frames, stamp, &after_apply)?;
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
        return Err(format!(
            "{member}_changed was not replayed between the first and second steps"
        ));
    }
    Ok(Ending::Passed)
}

async fn check_display_replay<R: RunnerRoute>(
    route: &R,
    stamp: Stamp,
    applied: &Value,
    marker: &str,
) -> Result<(), String> {
    let frames = stream(route, SubscribeFrom::Start).await?;
    let change = change_index(&frames, stamp, applied)?;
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
        return Err(format!(
            "{}_changed followed the replayed second-step display frames",
            stamp.member()
        ));
    }
    Ok(())
}

fn assistant_mid<'a>(rows: &'a [DisplayEntry], marker: &str) -> Result<&'a str, String> {
    rows.iter()
        .find(|entry| entry.row.role == "assistant" && entry.row.text.contains(marker))
        .map(|entry| entry.mid.as_str())
        .ok_or_else(|| format!("no assistant display row contains {marker:?}"))
}

fn change_index(frames: &[Frame], stamp: Stamp, applied: &Value) -> Result<usize, String> {
    let member = stamp.member();
    let mut changes = frames.iter().enumerate().filter_map(|(index, frame)| {
        let value = stamp.of_change(frame.event.as_ref()?)?;
        Some((index, frame, value))
    });
    let (index, frame, value) = changes
        .next()
        .ok_or_else(|| format!("{member}_changed is missing from durable replay"))?;
    if changes.next().is_some() {
        return Err(format!(
            "more than one {member}_changed in a run with one apply"
        ));
    }
    if frame.frame.kind != kinds::CONTROL || value != *applied {
        return Err(format!(
            "{member}_changed did not carry the applied {member} on the control lane"
        ));
    }
    Ok(index)
}
