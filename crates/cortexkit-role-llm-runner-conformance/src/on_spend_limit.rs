//! `on_spend_limit` on `session.send` (CONTRACT §9.33): a sender with nobody
//! waiting on its turn can ask the run to end at a person's spending limit
//! instead of filing a card and pausing.
//!
//! Only sends that start their own run on an idle session are sent. The
//! contract gives `on_spend_limit` to the run that the send starts; a send
//! that joins an already running turn as a steer does not change that run.
//!
//! Cases that need a spending limit at a chosen moment use
//! [`crate::LlmRunnerSubject::prepare_spend_limit`]. When the adapter cannot
//! drive that limit, they report not applicable rather than guessing from a
//! pause.

use std::time::{SystemTime, UNIX_EPOCH};

use cortexkit_role_llm_runner::{
    errors, ops,
    run::{states as run_states, RunReason, RunResult, RunStatus, RunStatusRequest},
    send::{
        states as send_states, OnSpendLimit, SendReply, SendState, ON_SPEND_LIMIT_FIELD,
        REASON_SPEND_LIMIT_REACHED,
    },
};
use serde_json::{json, Value};

use crate::{
    cases::{Case, Ending, Session},
    drive::{
        call, decode, expect_code, expect_error, expect_field, expect_ok, head, holding, read_all,
        require_send_run, result_marker, run_result, send_status, wait_run_end, MAX_POLLS,
    },
    subject::{Capability, LlmRunnerSubject, Script, ScriptedPart, ScriptedTurn, SpendLimitPoint},
    Reply, RunnerRoute,
};

const BEFORE_START: &str = "on_spend_limit_refuse_before_start";
const MID_RUN: &str = "on_spend_limit_refuse_mid_run";
const ABSENT_PAUSES: &str = "on_spend_limit_absent_pauses";
const REUSE: &str = "on_spend_limit_send_id_reuse";
const INVALID: &str = "on_spend_limit_invalid_refused";

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    match name {
        BEFORE_START => before_start(case).await,
        MID_RUN => mid_run(case).await,
        ABSENT_PAUSES => absent_pauses(case).await,
        REUSE => send_id_reuse(case).await,
        INVALID => invalid_refused(case).await,
        _ => Err(format!("unknown on_spend_limit case {name}")),
    }
}

/// A `budget/v1` `SpendLimit` at its daily limit, resetting in an hour so no
/// runner treats the window as already expired. Names are invented for the
/// case alone.
pub(crate) fn limit_value(project_id: String) -> Value {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX / 4))
        .unwrap_or_default();
    json!({
        "scope": "project",
        "id": project_id,
        "period": "day",
        "limit_nanos": 250_000_000,
        "spent_nanos": 250_000_000,
        "resets_at_ms": now_ms.saturating_add(3_600_000),
    })
}

async fn model_count<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &str,
) -> Result<usize, String> {
    case.subject
        .model_invocations(session)
        .await
        .map_err(|e| format!("model_invocations({session}): {e}"))
}

/// Arm the spending limit, or name why the case is not applicable when the
/// adapter has no fixture that can produce one at this point.
async fn arm_limit<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &str,
    point: SpendLimitPoint,
    limit: &Value,
) -> Result<Option<Ending>, String> {
    let armed = case
        .subject
        .prepare_spend_limit(session, point, limit)
        .await
        .map_err(|e| format!("prepare_spend_limit({point:?}) failed: {e}"))?;
    Ok(if armed {
        None
    } else {
        Some(Ending::Inapplicable(format!(
            "adapter cannot drive a spending limit at {point:?} (prepare_spend_limit)"
        )))
    })
}

/// `budget/v1` `SpendLimitReached` detail is `{limit, card_id?, keys_exhausted?}`. The `limit`
/// member relays the limit unchanged; `card_id` may still be present where an
/// older budget owner filed a card despite the run not waiting.
fn check_limit_detail(what: &str, detail: Option<&Value>, limit: &Value) -> Result<(), String> {
    let detail = detail
        .ok_or_else(|| format!("{what}: missing detail carrying the budget/v1 limit {limit}"))?;
    if !detail.is_object() || detail.get("limit") != Some(limit) {
        return Err(format!(
            "{what}: expected budget/v1 detail with limit {limit}, got {detail}"
        ));
    }
    Ok(())
}

/// Compare the `limit` inside a typed `spend_limit` member (on `RunResult`,
/// `RunStatus` or `HeadMeta`) without naming the budget crate type.
fn check_spend_limit_json(what: &str, member: Option<&Value>, limit: &Value) -> Result<(), String> {
    let value = member
        .ok_or_else(|| format!("{what}: spend_limit member absent while paused for spend_limit"))?;
    if value.get("limit") != Some(limit) {
        return Err(format!(
            "{what}: spend_limit member {value} does not carry the reached limit {limit}"
        ));
    }
    Ok(())
}

async fn run_until_settled<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    run_id: &str,
) -> Result<RunResult, String> {
    for _ in 0..MAX_POLLS {
        let result = run_result(&session.route, run_id).await?;
        if result.state == run_states::PAUSED || result.run_state().is_terminal() {
            return Ok(result);
        }
        case.subject.pause().await;
    }
    Err(format!(
        "run {run_id} neither paused nor ended within {MAX_POLLS} polls"
    ))
}

async fn check_not_paused_on_head<R: RunnerRoute>(route: &R) -> Result<(), String> {
    let snapshot = head(route).await?;
    if snapshot.last_run_spend_limit.is_some()
        || snapshot
            .last_run_state
            .as_ref()
            .is_some_and(|last| last.state == "paused")
    {
        return Err(format!(
            "session.head still reports a paused spending limit: {:?}",
            snapshot.last_run_state
        ));
    }
    Ok(())
}

async fn before_start<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
) -> Result<Ending, String> {
    let session = case
        .open(
            BEFORE_START,
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![case.mint.text("limit-first-answer").0]),
                    ScriptedTurn::new(vec![case.mint.text("limit-second-answer").0]),
                ],
            },
        )
        .await?;
    let limit = limit_value(case.mint.next("spend-limit-project"));
    if let Some(ending) = arm_limit(
        case,
        &session.name,
        SpendLimitPoint::BeforeFirstStep,
        &limit,
    )
    .await?
    {
        return Ok(ending);
    }
    let before_models = model_count(case, &session.name).await?;
    let (_, before_messages) = read_all(&session.route).await?;
    let prompt = case.mint.next("spend-refuse-prompt");
    let send_id = case.mint.next("spend-refuse-send");
    let mut params = case.params(&session, &prompt, &send_id, Some("queue"));
    params["on_spend_limit"] = json!("refuse");

    match call(&session.route, ops::SESSION_SEND, params.clone()).await? {
        Reply::Error(error) => {
            expect_code(
                "send refused at spending limit",
                &error,
                errors::SPEND_LIMIT_REACHED,
            )?;
            check_limit_detail("send refusal", error.detail.as_ref(), &limit)?;
            if model_count(case, &session.name).await? != before_models {
                return Err("refused send reached the model".into());
            }
            let (_, after_messages) = read_all(&session.route).await?;
            if after_messages != before_messages {
                return Err(
                    "session.send was refused with spend_limit_reached but stored messages".into(),
                );
            }
            check_not_paused_on_head(&session.route).await?;
            Ok(Ending::Passed)
        }
        Reply::Response(body) => {
            let reply: SendReply = decode("session.send", body)?;
            let run_id = require_send_run(
                case.subject,
                &session.route,
                case.declared,
                &send_id,
                &reply,
            )
            .await?;
            let result = run_until_settled(case, &session, &run_id).await?;
            if result.state == run_states::PAUSED || reply.state == send_states::PAUSED {
                return Err(
                    "run paused for a spending limit although on_spend_limit was refuse".into(),
                );
            }
            if result.state != run_states::ERROR {
                return Err(format!(
                    "accepted refuse send's run ended in state {}, expected error",
                    result.state
                ));
            }
            if result.spend_limit.is_some() {
                return Err("ended run still carries spend_limit".into());
            }
            let error = result
                .error
                .as_ref()
                .ok_or("run ended error without an error object")?;
            if error.provider_code != errors::SPEND_LIMIT_REACHED {
                return Err(format!(
                    "run error provider_code is {}, expected {}",
                    error.provider_code,
                    errors::SPEND_LIMIT_REACHED
                ));
            }
            check_limit_detail("run error", error.detail.as_ref(), &limit)?;

            let again: SendReply = decode(
                "re-send of spend-limit undelivered send",
                expect_ok(
                    "re-send of spend-limit undelivered send",
                    call(&session.route, ops::SESSION_SEND, params).await?,
                )?,
            )?;
            check_not_delivered("re-send", &again)?;
            if case.declared.contains(&Capability::SendStatus) {
                let status = send_status(&session.route, &send_id).await?;
                check_not_delivered("session.send_status", &status)?;
            }
            if model_count(case, &session.name).await? != before_models {
                return Err("undelivered refuse send's run took a model step".into());
            }
            check_not_paused_on_head(&session.route).await?;
            Ok(Ending::Passed)
        }
    }
}

fn check_not_delivered(what: &str, reply: &SendReply) -> Result<(), String> {
    if reply.send_state() != SendState::NotDelivered
        || reply.reason.as_deref() != Some(REASON_SPEND_LIMIT_REACHED)
        || reply.delivered.is_some()
    {
        return Err(format!(
            "{what}: expected not_delivered with reason {REASON_SPEND_LIMIT_REACHED} and no \
             delivery receipt, got {reply:?}"
        ));
    }
    Ok(())
}

async fn mid_run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
) -> Result<Ending, String> {
    let tool = case.mint.call("spend-limit-tool");
    let session = case
        .open(
            MID_RUN,
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![ScriptedPart::ToolCall(tool.clone())]),
                    ScriptedTurn::new(vec![case.mint.text("must-not-be-requested").0]),
                ],
            },
        )
        .await?;
    let limit = limit_value(case.mint.next("mid-run-limit-project"));
    if let Some(ending) = arm_limit(
        case,
        &session.name,
        SpendLimitPoint::AfterToolResults,
        &limit,
    )
    .await?
    {
        return Ok(ending);
    }
    let before_models = model_count(case, &session.name).await?;
    let prompt = case.mint.next("mid-run-prompt");
    let send_id = case.mint.next("mid-run-send");
    let mut params = case.params(&session, &prompt, &send_id, Some("queue"));
    params["on_spend_limit"] = json!(OnSpendLimit::Refuse.as_str());
    let reply: SendReply = decode(
        "mid-run refuse send",
        expect_ok(
            "mid-run refuse send",
            call(&session.route, ops::SESSION_SEND, params).await?,
        )?,
    )?;
    let run_id = require_send_run(
        case.subject,
        &session.route,
        case.declared,
        &send_id,
        &reply,
    )
    .await?;
    let result = run_until_settled(case, &session, &run_id).await?;
    if result.state == run_states::PAUSED {
        return Err("mid-run spending limit paused a refuse run instead of ending it".into());
    }
    if result.state != run_states::ERROR {
        return Err(format!(
            "mid-run refuse run ended in state {}, expected error",
            result.state
        ));
    }
    if result.spend_limit.is_some() {
        return Err("ended mid-run error carries spend_limit".into());
    }
    let error = result
        .error
        .as_ref()
        .ok_or("mid-run run ended error without an error object")?;
    if error.provider_code != errors::SPEND_LIMIT_REACHED {
        return Err(format!(
            "mid-run error provider_code is {}, expected {}",
            error.provider_code,
            errors::SPEND_LIMIT_REACHED
        ));
    }
    check_limit_detail("mid-run error", error.detail.as_ref(), &limit)?;
    if error.cause.is_some() {
        return Err(format!(
            "mid-run spend_limit_reached error must leave cause absent, got {:?}",
            error.cause
        ));
    }
    check_not_paused_on_head(&session.route).await?;

    let after_models = model_count(case, &session.name).await?;
    if after_models != before_models + 1 {
        return Err(format!(
            "expected exactly one model request before the limit ended the run, but model \
             invocations went from {before_models} to {after_models}"
        ));
    }
    if case.subject.tool_invocations(&tool.arguments).await != 1 {
        return Err("scripted tool did not run exactly once".into());
    }
    let (_, messages) = read_all(&session.route).await?;
    if holding(&messages, &result_marker(&tool)) != 1 {
        return Err("tool result missing from history after mid-run spend-limit end".into());
    }
    if holding(&messages, &prompt) != 1 {
        return Err("send's prompt missing from history after mid-run spend-limit end".into());
    }
    Ok(Ending::Passed)
}

async fn absent_pauses<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
) -> Result<Ending, String> {
    let session = case
        .open(
            ABSENT_PAUSES,
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![case.mint.text("after-pause-answer").0]),
                    ScriptedTurn::new(vec![case.mint.text("second-answer").0]),
                ],
            },
        )
        .await?;
    let limit = limit_value(case.mint.next("absent-limit-project"));
    if let Some(ending) = arm_limit(
        case,
        &session.name,
        SpendLimitPoint::BeforeFirstStep,
        &limit,
    )
    .await?
    {
        return Ok(ending);
    }
    let prompt = case.mint.next("absent-prompt");
    let send_id = case.mint.next("absent-send");
    let params = case.params(&session, &prompt, &send_id, Some("queue"));
    if params.get("on_spend_limit").is_some() {
        return Err("kit built an on_spend_limit member on an absent send".into());
    }
    let reply: SendReply = decode(
        "send without on_spend_limit",
        expect_ok(
            "send without on_spend_limit",
            call(&session.route, ops::SESSION_SEND, params).await?,
        )?,
    )?;
    let run_id = require_send_run(
        case.subject,
        &session.route,
        case.declared,
        &send_id,
        &reply,
    )
    .await?;
    let result = run_until_settled(case, &session, &run_id).await?;
    if result.state != run_states::PAUSED {
        return Err(format!(
            "run without on_spend_limit ended in state {} instead of pausing for the spending limit",
            result.state
        ));
    }
    if result.reason.as_deref() != Some("spend_limit") {
        return Err(format!(
            "paused run reason is {:?}, expected spend_limit",
            result.reason
        ));
    }
    let spend = result.spend_limit.as_ref();
    let spend_json = spend
        .map(serde_json::to_value)
        .transpose()
        .map_err(|e| e.to_string())?;
    check_spend_limit_json("run.result", spend_json.as_ref(), &limit)?;

    let snapshot = head(&session.route).await?;
    if let Some(last) = &snapshot.last_run_state {
        if last.state != "paused" || last.reason.as_deref() != Some("spend_limit") {
            return Err(format!(
                "session.head last_run_state disagrees with pause: {last:?}"
            ));
        }
    } else {
        return Err("session.head omitted last_run_state for a paused run".into());
    }
    let head_spend = snapshot.last_run_spend_limit.as_ref();
    let head_spend_json = head_spend
        .map(serde_json::to_value)
        .transpose()
        .map_err(|e| e.to_string())?;
    check_spend_limit_json("session.head", head_spend_json.as_ref(), &limit)?;

    if case.declared.contains(&Capability::RunStatus) {
        let params = serde_json::to_value(RunStatusRequest::new().with_run_id(&run_id))
            .map_err(|e| e.to_string())?;
        let status: RunStatus = decode(
            "run.status of spend-limit pause",
            expect_ok(
                "run.status of spend-limit pause",
                call(&session.route, ops::RUN_STATUS, params).await?,
            )?,
        )?;
        if status.state != "paused" || status.reason != Some(RunReason::SpendLimit) {
            return Err(format!(
                "run.status disagrees with pause: state {}, reason {:?}",
                status.state, status.reason
            ));
        }
        let status_spend = status.spend_limit.as_ref();
        let status_spend_json = status_spend
            .map(serde_json::to_value)
            .transpose()
            .map_err(|e| e.to_string())?;
        check_spend_limit_json("run.status", status_spend_json.as_ref(), &limit)?;
    }
    Ok(Ending::Passed)
}

fn retry_params<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    prompt: &str,
    send_id: &str,
    on_spend_limit: Option<&str>,
) -> Value {
    let mut params = case.params(session, prompt, send_id, Some("queue"));
    match on_spend_limit {
        Some(word) => params["on_spend_limit"] = json!(word),
        None => {
            params
                .as_object_mut()
                .expect("send params are an object")
                .remove(ON_SPEND_LIMIT_FIELD);
        }
    }
    params
}

async fn send_with<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    prompt: &str,
    send_id: &str,
    on_spend_limit: Option<&str>,
) -> Result<SendReply, String> {
    let params = retry_params(case, session, prompt, send_id, on_spend_limit);
    decode(
        "session.send",
        expect_ok(
            "session.send retry expected to succeed",
            call(&session.route, ops::SESSION_SEND, params).await?,
        )?,
    )
}

async fn expect_reuse_refusal<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    prompt: &str,
    send_id: &str,
    on_spend_limit: Option<&str>,
) -> Result<(), String> {
    let what = format!("same send_id re-sent with on_spend_limit {on_spend_limit:?}");
    let params = retry_params(case, session, prompt, send_id, on_spend_limit);
    let error = expect_error(
        &what,
        call(&session.route, ops::SESSION_SEND, params).await?,
    )?;
    expect_field(&what, &error, errors::SEND_ID_REUSE, ON_SPEND_LIMIT_FIELD)
}

fn same_run(first: &SendReply, retry: &SendReply) -> Result<(), String> {
    if first.run_id.is_some() && first.run_id != retry.run_id {
        return Err(format!(
            "retry named another run: {:?} then {:?}",
            first.run_id, retry.run_id
        ));
    }
    Ok(())
}

async fn send_id_reuse<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
) -> Result<Ending, String> {
    let mut session = case
        .open(
            REUSE,
            Script {
                turns: (0..6)
                    .map(|_| ScriptedTurn::new(vec![case.mint.text("reuse-answer").0]))
                    .collect(),
            },
        )
        .await?;

    // First "refuse": a retry with "refuse" or omitted must replay, one with
    // "wait" or omitted differs from "refuse" and is refused. Omitted and
    // "wait" are interchangeable, so they cannot pair with "refuse".
    let mut last_run: Option<String> = None;
    let mut written_prompts = Vec::new();
    let id_refuse = case.mint.next("reuse-refuse-id");
    let prompt_refuse = case.mint.next("reuse-refuse-prompt");
    let first_refuse = send_with(
        case,
        &session,
        &prompt_refuse,
        &id_refuse,
        Some(OnSpendLimit::Refuse.as_str()),
    )
    .await?;
    session.first = Some((id_refuse.clone(), prompt_refuse.clone()));
    last_run = Some(
        wait_run_end(
            case.subject,
            &session.route,
            case.declared,
            last_run.as_deref(),
            &first_refuse,
        )
        .await?
        .run_id,
    );
    written_prompts.push(prompt_refuse.clone());
    same_run(
        &first_refuse,
        &send_with(
            case,
            &session,
            &prompt_refuse,
            &id_refuse,
            Some(OnSpendLimit::Refuse.as_str()),
        )
        .await?,
    )?;
    expect_reuse_refusal(case, &session, &prompt_refuse, &id_refuse, None).await?;
    expect_reuse_refusal(
        case,
        &session,
        &prompt_refuse,
        &id_refuse,
        Some(OnSpendLimit::Wait.as_str()),
    )
    .await?;

    // First absent, then absent after "wait": absent equals wait on retry in
    // both directions, while "refuse" is refused.
    for first_word in [None, Some(OnSpendLimit::Wait.as_str())] {
        let send_id = case.mint.next("reuse-wait-id");
        let prompt = case.mint.next("reuse-wait-prompt");
        let first = send_with(case, &session, &prompt, &send_id, first_word).await?;
        last_run = Some(
            wait_run_end(
                case.subject,
                &session.route,
                case.declared,
                last_run.as_deref(),
                &first,
            )
            .await?
            .run_id,
        );
        written_prompts.push(prompt.clone());
        let other_word = match first_word {
            None => Some(OnSpendLimit::Wait.as_str()),
            _ => None,
        };
        let retry = send_with(case, &session, &prompt, &send_id, other_word).await?;
        same_run(&first, &retry)?;
        expect_reuse_refusal(
            case,
            &session,
            &prompt,
            &send_id,
            Some(OnSpendLimit::Refuse.as_str()),
        )
        .await?;
    }

    let (_, messages) = read_all(&session.route).await?;
    for prompt in &written_prompts {
        if holding(&messages, prompt) != 1 {
            return Err(format!("prompt {prompt:?} written more or less than once"));
        }
    }
    Ok(Ending::Passed)
}

async fn invalid_refused<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
) -> Result<Ending, String> {
    let session = case
        .open(
            INVALID,
            Script {
                turns: (0..4)
                    .map(|_| ScriptedTurn::new(vec![case.mint.text("invalid-answer").0]))
                    .collect(),
            },
        )
        .await?;
    let before_models = model_count(case, &session.name).await?;
    let mut prompts = Vec::new();
    for (label, value) in [
        ("null", Value::Null),
        ("unknown word", json!("sometimes")),
        ("non-string", json!(7)),
    ] {
        let prompt = case.mint.next("invalid-prompt");
        let send_id = case.mint.next("invalid-send");
        let mut params = case.params(&session, &prompt, &send_id, Some("queue"));
        params[ON_SPEND_LIMIT_FIELD] = value;
        let what = format!("on_spend_limit {label}");
        let error = expect_error(
            &what,
            call(&session.route, ops::SESSION_SEND, params).await?,
        )?;
        expect_field(&what, &error, errors::INVALID_PARAMS, ON_SPEND_LIMIT_FIELD)?;
        prompts.push(prompt);
    }
    let (_, messages) = read_all(&session.route).await?;
    for prompt in &prompts {
        if holding(&messages, prompt) != 0 {
            return Err(format!("refused on_spend_limit send wrote {prompt:?}"));
        }
    }
    if model_count(case, &session.name).await? != before_models {
        return Err("refused on_spend_limit send started model work".into());
    }
    Ok(Ending::Passed)
}
