//! Control-only subscriptions keep durable records while leaving out live words.

use std::time::Duration;

use cortexkit_role_llm_runner::{
    errors,
    live::{LiveEvent, LiveSubscribeRequest, SubscribeLanes, EVENT_FIELD, SEQ_FIELD},
    ops,
    send::SendReply,
    subscribe::{kinds, SubscribeFrom},
};
use serde_json::{json, Map, Value};

use crate::{
    cases::{Case, Ending},
    drive::{call, decode, expect_field, expect_ok, wait_run_end},
    live::{check_seq, decode_frames, stream_params, Frame},
    subject::{Capability, LlmRunnerSubject, Script, ScriptedPart, ScriptedTurn},
    OpenSubscription, RunnerRoute, ScriptedToolCall, SubscribeOutcome,
};

const OPEN_REQUIRED: &str = "the adapter does not implement RunnerRoute::open_subscription";
const QUIET_WINDOW: Duration = Duration::from_millis(250);
const END_WAIT: Duration = Duration::from_secs(10);

fn missing_open() -> Ending {
    Ending::Skipped {
        missing: Vec::new(),
        reason: OPEN_REQUIRED.into(),
    }
}

pub(crate) async fn run<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    match name {
        "subscribe_lanes_live_broadcast" => return broadcast(case).await,
        "subscribe_lanes_switch" => return switch(case).await,
        "subscribe_lanes_invalid" => invalid(case).await?,
        "subscribe_lanes_display_options" => return display_options(case).await,
        "subscribe_lanes_seq"
        | "subscribe_lanes_attach_replay"
        | "subscribe_lanes_both_and_default" => {
            held_case(case, name).await?;
        }
        _ => return Err(format!("unknown subscription-lanes case {name}")),
    }
    Ok(Ending::Passed)
}

fn params(from: SubscribeFrom, lanes: SubscribeLanes) -> Value {
    serde_json::to_value(LiveSubscribeRequest::new(from).with_lanes(lanes)).expect("serializes")
}

type Cursor = Map<String, Value>;
type Control = (Cursor, Map<String, Value>);

fn controls(frames: &[Frame]) -> Result<Vec<Control>, String> {
    frames
        .iter()
        .filter(|f| f.frame.kind == kinds::CONTROL)
        .map(|f| {
            let cursor = f
                .frame
                .cursor
                .clone()
                .ok_or("a control frame has no durable cursor")?;
            let mut body = f.frame.body.clone();
            // seq is per subscription; cursors and every other wire member are not.
            body.remove(SEQ_FIELD);
            Ok((cursor, body))
        })
        .collect()
}

fn only_controls(frames: &[Frame]) -> Result<Vec<Control>, String> {
    for (i, f) in frames.iter().enumerate() {
        match (f.frame.kind.as_str(), &f.event) {
            (kinds::CONTROL, _) => (),
            (kinds::DISPLAY, Some(LiveEvent::DisplayGap(_))) if i + 1 == frames.len() => (),
            _ => {
                return Err(format!(
                    "control-only subscription sent a non-control frame: {:?}",
                    f.frame
                ))
            }
        }
    }
    controls(frames)
}

fn same_controls(what: &str, got: &[Control], want: &[Control]) -> Result<(), String> {
    if got == want {
        return Ok(());
    }
    let first = got
        .iter()
        .zip(want)
        .position(|(got, want)| got != want)
        .unwrap_or_else(|| got.len().min(want.len()));
    Err(format!("{what}: control records differ at index {first} ({} received, {} expected): got {:?}, expected {:?}",
        got.len(), want.len(), got.get(first), want.get(first)))
}

fn suffix<'a>(records: &'a [Control], after: &Cursor) -> Result<&'a [Control], String> {
    let index = records
        .iter()
        .position(|(cursor, _)| cursor == after)
        .ok_or("durable replay does not contain the cursor being resumed")?;
    Ok(&records[index + 1..])
}

async fn open<R: RunnerRoute>(
    route: &R,
    request: Value,
) -> Result<Option<Box<dyn OpenSubscription>>, String> {
    route
        .open_subscription(request)
        .await
        .map_err(|e| format!("opening session.subscribe: {}", e.message))
}

/// Read until the end of `run_id` has arrived and the stream is quiet. On a busy
/// computer the last frames can come long after the run's own end was read.
async fn drain(stream: &mut dyn OpenSubscription, run_id: &str) -> Result<Vec<Frame>, String> {
    let mut frames = Vec::new();
    let mut ended = false;
    for _ in 0..4096 {
        match stream
            .next_frame(if ended { QUIET_WINDOW } else { END_WAIT })
            .await
            .map_err(|e| format!("reading session.subscribe: {}", e.message))?
        {
            Some(frame) => {
                let event = &frame[EVENT_FIELD];
                ended |= event["type"] == "run_finished" && event["run_id"] == run_id;
                frames.push(frame);
            }
            None => return decode_frames(frames),
        }
    }
    Err("session.subscribe did not go quiet within 4096 frames".into())
}

fn finished(frames: &[Frame], run_id: &str) -> bool {
    frames.iter().any(|f| matches!(&f.event, Some(LiveEvent::RunFinished(run)) if f.frame.kind == kinds::CONTROL && run.run_id == run_id))
}

fn saw_text(frames: &[Frame]) -> bool {
    frames.iter().any(|f| matches!(&f.event, Some(LiveEvent::TextDelta(text)) if f.frame.kind == kinds::DISPLAY && !text.delta.is_empty()))
}

async fn broadcast<S: LlmRunnerSubject>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let tool = case.mint.call("lanes-tool");
    let mut session = case
        .open(
            "lanes-broadcast",
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![case.mint.text("lanes-warmup").0]),
                    ScriptedTurn::new(vec![
                        case.mint.text("lanes-before-tool").0,
                        ScriptedPart::ToolCall(tool.clone()),
                    ]),
                    ScriptedTurn::new(vec![case.mint.text("lanes-after-tool").0]),
                ],
            },
        )
        .await?;
    // Admit the session first; neither live attach should see a snapshot.
    case.run_prompt(&mut session, &case.mint.next("lanes-warmup-prompt"))
        .await?;
    let Some(mut all) = open(
        &session.route,
        params(SubscribeFrom::Live, SubscribeLanes::ControlAndDisplay),
    )
    .await?
    else {
        return Ok(missing_open());
    };
    let mut control = open(
        &session.route,
        params(SubscribeFrom::Live, SubscribeLanes::Control),
    )
    .await?
    .ok_or(OPEN_REQUIRED)?;
    let (_, end) = case
        .run_prompt(&mut session, &case.mint.next("lanes-live-prompt"))
        .await?;
    let shown = drain(&mut *all, &end.run_id).await?;
    let quiet = drain(&mut *control, &end.run_id).await?;
    let started = shown.iter().any(|f| matches!(&f.event, Some(LiveEvent::ToolStarted(t)) if f.frame.kind == kinds::CONTROL && t.tool_call_id == tool.tool_call_id));
    let result = shown.iter().any(|f| matches!(&f.event, Some(LiveEvent::ToolFinished(t)) if f.frame.kind == kinds::CONTROL && t.tool_call_id == tool.tool_call_id));
    if !saw_text(&shown) || !started || !result || !finished(&shown, &end.run_id) {
        return Err("both-lanes live broadcast must include text, tool_started, tool_finished, and run_finished".into());
    }
    same_controls(
        "live broadcast",
        &only_controls(&quiet)?,
        &controls(&shown)?,
    )?;
    check_seq("on a control-only live broadcast", &quiet)?;
    Ok(Ending::Passed)
}

async fn switch<S: LlmRunnerSubject>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let mut session = case
        .open(
            "lanes-switch",
            Script {
                turns: (0..3)
                    .map(|_| ScriptedTurn::new(vec![case.mint.text("lanes-switch-text").0]))
                    .collect(),
            },
        )
        .await?;
    let (_, first) = case
        .run_prompt(&mut session, &case.mint.next("lanes-switch-first"))
        .await?;
    let Some(mut old) = open(
        &session.route,
        params(SubscribeFrom::Start, SubscribeLanes::Control),
    )
    .await?
    else {
        return Ok(missing_open());
    };
    let initial = drain(&mut *old, &first.run_id).await?;
    if !finished(&initial, &first.run_id) {
        return Err("the original subscription did not replay the first run's end".into());
    }
    let (applied, _) = only_controls(&initial)?
        .pop()
        .ok_or("no control cursor to switch from")?;
    // More records become durable while the first stream is still open, but
    // the reader has not yet applied them. The second stream must replay them.
    let (_, between) = case
        .run_prompt(&mut session, &case.mint.next("lanes-switch-between"))
        .await?;
    let mut new = open(
        &session.route,
        params(
            SubscribeFrom::After(applied.clone()),
            SubscribeLanes::ControlAndDisplay,
        ),
    )
    .await?
    .ok_or(OPEN_REQUIRED)?;
    let mut resumed = drain(&mut *new, &between.run_id).await?;
    if !finished(&resumed, &between.run_id) {
        return Err("the switched subscription did not replay the intervening run's end".into());
    }
    let (_, last) = case
        .run_prompt(&mut session, &case.mint.next("lanes-switch-last"))
        .await?;
    let live = drain(&mut *new, &last.run_id).await?;
    if !saw_text(&live) || !finished(&live, &last.run_id) {
        return Err(
            "the switched subscription did not receive subsequent live words and run end".into(),
        );
    }
    resumed.extend(live);
    let history = controls(
        &stream_params(
            &session.route,
            params(SubscribeFrom::Start, SubscribeLanes::ControlAndDisplay),
        )
        .await?,
    )?;
    let expected = suffix(&history, &applied)?;
    same_controls(
        "switch from the last applied cursor",
        &controls(&resumed)?,
        expected,
    )?;
    same_controls(
        "old subscription during the switch",
        &controls(&drain(&mut *old, &last.run_id).await?)?,
        expected,
    )?;
    Ok(Ending::Passed)
}

async fn held_case<S: LlmRunnerSubject>(case: &Case<'_, S>, name: &str) -> Result<(), String>
where
    S::Route: RunnerRoute,
{
    let earlier = case.mint.call("lanes-earlier-tool");
    let mut held = case.mint.call("lanes-held-tool");
    held.hold = true;
    let (text, marker) = case.mint.text("lanes-held-text");
    let session = case
        .open(
            "lanes-held",
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![ScriptedPart::ToolCall(earlier)]),
                    ScriptedTurn::new(vec![text, ScriptedPart::ToolCall(held.clone())]),
                    ScriptedTurn::new(vec![case.mint.text("lanes-after-held-tool").0]),
                ],
            },
        )
        .await?;
    let send = case.params(
        &session,
        &case.mint.next("lanes-held-prompt"),
        &case.mint.next("send"),
        None,
    );
    let reply: SendReply = decode(
        "session.send",
        expect_ok(
            "session.send",
            call(&session.route, ops::SESSION_SEND, send).await?,
        )?,
    )?;
    case.subject
        .await_tool_call(&held.arguments)
        .await
        .map_err(|e| format!("waiting for the held tool: {e}"))?;
    let checked = match name {
        "subscribe_lanes_seq" => seq(&session.route).await,
        "subscribe_lanes_attach_replay" => attach(&session.route, &held).await,
        _ => both_and_default(&session.route, &marker).await,
    };
    let released = case.subject.release_tool_call(&held.arguments).await;
    checked?;
    released.map_err(|e| format!("releasing the held tool: {e}"))?;
    wait_run_end(case.subject, &session.route, case.declared, None, &reply).await?;
    Ok(())
}

async fn seq<R: RunnerRoute>(route: &R) -> Result<(), String> {
    let shown = stream_params(
        route,
        params(SubscribeFrom::Start, SubscribeLanes::ControlAndDisplay),
    )
    .await?;
    let quiet = stream_params(route, params(SubscribeFrom::Start, SubscribeLanes::Control)).await?;
    if !saw_text(&shown) || only_controls(&quiet)?.len() < 2 {
        return Err(
            "the seq probe needs omitted display words and at least two control frames".into(),
        );
    }
    check_seq("on a control-only stream while words are omitted", &quiet)
}

async fn attach<R: RunnerRoute>(route: &R, held: &ScriptedToolCall) -> Result<(), String> {
    let full = stream_params(
        route,
        params(SubscribeFrom::Start, SubscribeLanes::ControlAndDisplay),
    )
    .await?;
    let mid = full
        .iter()
        .find_map(|f| match &f.event {
            Some(LiveEvent::ToolStarted(tool)) if tool.tool_call_id == held.tool_call_id => {
                Some(&tool.mid)
            }
            _ => None,
        })
        .ok_or("durable history has no tool_started for the held call")?;
    let history = controls(&full)?;
    let first = history
        .iter()
        .position(|(_, body)| {
            body.get(EVENT_FIELD)
                .is_some_and(|event| event["type"] == "message_started" && event["mid"] == *mid)
        })
        .ok_or("durable history has no message_started for the held call's message")?;
    if first == 0 || first + 1 >= history.len() {
        return Err(
            "the replay probe needs earlier records and more than one current-step control".into(),
        );
    }
    for (from, expected, what) in [
        (
            SubscribeFrom::Start,
            history.as_slice(),
            "control-only start replay",
        ),
        (
            SubscribeFrom::Live,
            &history[first..],
            "control-only live attach",
        ),
        (
            SubscribeFrom::After(history[first].0.clone()),
            &history[first + 1..],
            "control-only cursor replay",
        ),
    ] {
        let frames = stream_params(route, params(from, SubscribeLanes::Control)).await?;
        same_controls(what, &only_controls(&frames)?, expected)?;
    }
    Ok(())
}

async fn both_and_default<R: RunnerRoute>(route: &R, marker: &str) -> Result<(), String> {
    let default = json!({"from": "live"});
    let canonical = params(SubscribeFrom::Live, SubscribeLanes::ControlAndDisplay);
    let reversed = json!({"from": "live", "lanes": ["display", "control"]});
    let mut baseline: Option<Vec<Control>> = None;
    for request in [default, canonical, reversed] {
        let frames = stream_params(route, request.clone()).await?;
        let mut display = frames.iter().filter(|f| f.frame.kind == kinds::DISPLAY);
        if !matches!(
            display.next().and_then(|f| f.event.as_ref()),
            Some(LiveEvent::DisplayReset)
        ) || !display.any(
            |f| matches!(&f.event, Some(LiveEvent::TextDelta(text)) if text.delta.contains(marker)),
        ) {
            return Err(format!(
                "{request} did not replay display_reset followed by the held text"
            ));
        }
        let got = controls(&frames)?;
        if let Some(expected) = &baseline {
            same_controls("explicit both lanes vs omitted lanes", &got, expected)?;
        } else {
            baseline = Some(got);
        }
    }
    Ok(())
}

async fn invalid<S: LlmRunnerSubject>(case: &Case<'_, S>) -> Result<(), String>
where
    S::Route: RunnerRoute,
{
    let session = case
        .open("lanes-invalid", Script { turns: Vec::new() })
        .await?;
    for lanes in [
        json!([]),
        json!(["display"]),
        json!(["control", "control"]),
        json!(["control", "words"]),
        json!("control"),
    ] {
        let what = format!("session.subscribe with lanes {lanes}");
        match session
            .route
            .subscribe(json!({"from": "live", "lanes": lanes}))
            .await
            .map_err(|e| format!("{what}: {}", e.message))?
        {
            SubscribeOutcome::Refused(error) => {
                expect_field(&what, &error, errors::INVALID_PARAMS, "lanes")?
            }
            SubscribeOutcome::Events(_) => {
                return Err(format!(
                    "{what} was accepted instead of invalid_params naming lanes"
                ))
            }
        }
    }
    Ok(())
}

async fn display_options<S: LlmRunnerSubject>(case: &Case<'_, S>) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let live_ids = case.declared.contains(&Capability::LiveIds);
    let block_order = case.declared.contains(&Capability::BlockOrder);
    if !live_ids && !block_order {
        return Ok(Ending::Inapplicable(
            "neither live_ids nor block_order is declared".into(),
        ));
    }
    let tool = case.mint.call("lanes-display-option-tool");
    let mut session = case
        .open(
            "lanes-display-options",
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![
                        case.mint.text("lanes-display-option-text").0,
                        ScriptedPart::ToolCall(tool.clone()),
                    ]),
                    ScriptedTurn::new(vec![case.mint.text("lanes-display-option-end").0]),
                ],
            },
        )
        .await?;
    case.run_prompt(&mut session, &case.mint.next("lanes-display-option-prompt"))
        .await?;
    let request =
        LiveSubscribeRequest::new(SubscribeFrom::Start).with_lanes(SubscribeLanes::Control);
    let plain = stream_params(
        &session.route,
        serde_json::to_value(&request).expect("serializes"),
    )
    .await?;
    let request = request
        .with_live_ids(live_ids)
        .with_block_order(block_order);
    let with_options = stream_params(
        &session.route,
        serde_json::to_value(request).expect("serializes"),
    )
    .await?;
    let got = only_controls(&with_options)?;
    let mut message = false;
    let mut started = false;
    for (_, body) in &got {
        let Some(event) = body.get(EVENT_FIELD) else {
            continue;
        };
        if event["type"] == "message_started" {
            message = true;
            if event.get("live_id").is_some() {
                return Err("control-only message_started carries live_id".into());
            }
        }
        if event["type"] == "tool_started" && event["tool_call_id"] == tool.tool_call_id {
            started = true;
            if event.get("order").is_some() {
                return Err("control-only tool_started carries order".into());
            }
        }
    }
    if !message || !started {
        return Err(
            "the display-options probe needs message_started and the scripted tool_started".into(),
        );
    }
    same_controls(
        "display options on a control-only subscription",
        &got,
        &only_controls(&plain)?,
    )?;
    Ok(Ending::Passed)
}
