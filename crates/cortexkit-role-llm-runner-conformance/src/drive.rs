//! Requests the cases share: sending, reading and waiting for a run, each
//! decoded with the role crate's types.

use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicU64, Ordering},
};

use cortexkit_role_llm_runner::{
    capabilities, errors, ops,
    read::{HeadMeta, HeadModel, ReadMessage, ReadPage, ReadRequest},
    run::{RunResult, RunResultRequest, RunState},
    send::SendReply,
    send_status::SendStatusRequest,
};
use serde_json::{json, Map, Value};
use subc_protocol::ErrorBody;

use crate::{
    route::{Reply, RunnerRoute},
    subject::{Capability, LlmRunnerSubject, ScriptedPart, ScriptedToolCall},
    SCRIPTED_TOOL,
};

/// How many times a polling loop asks before giving up, pausing between asks.
pub const MAX_POLLS: usize = 400;

/// How many pages a full read follows before it gives up.
pub const MAX_PAGES: usize = 10_000;

/// Mints names and markers that are unique within one run, so a session
/// name, a `send_id` or a marker string is never used twice.
#[derive(Default)]
pub struct Mint(AtomicU64);

impl Mint {
    pub fn next(&self, what: &str) -> String {
        let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        format!("cf-{what}-{n}")
    }

    /// A text part holding a fresh marker. Returns the part and its marker.
    pub fn text(&self, what: &str) -> (ScriptedPart, String) {
        let marker = self.next(what);
        (ScriptedPart::Text(marker.clone()), marker)
    }

    /// A call to the scripted tool with fresh, unique arguments and result.
    pub fn call(&self, tool_call_id: &str) -> ScriptedToolCall {
        let marker = self.next("call");
        ScriptedToolCall {
            tool_call_id: tool_call_id.to_owned(),
            tool: SCRIPTED_TOOL.to_owned(),
            arguments: json!({ "marker": format!("{marker}-args") }),
            result: json!({ "marker": format!("{marker}-result") }),
            hold: false,
        }
    }
}

/// The marker string inside a scripted call's result.
pub fn result_marker(call: &ScriptedToolCall) -> String {
    call.result["marker"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

pub async fn call<R: RunnerRoute>(route: &R, method: &str, params: Value) -> Result<Reply, String> {
    let params = if matches!(method, ops::SESSION_SEND | ops::SESSION_ADOPT) {
        prepare_send(route, params).await?
    } else {
        params
    };
    request(route, method, params).await
}

/// Resolve the retention policy before a send. Retry cases can keep these
/// params and resend them unchanged even if the session's head has changed.
pub async fn prepare_send<R: RunnerRoute>(route: &R, mut params: Value) -> Result<Value, String> {
    if params.get("retention").is_none() && params.get("retention_policy").is_none() {
        let describe = route
            .request(ops::ROLE_DESCRIBE, json!({}))
            .await
            .map_err(|e| format!("role.describe: {}", e.message))?;
        if let Reply::Response(value) = describe {
            if value["capabilities"]
                .as_array()
                .is_some_and(|groups| groups.iter().any(|g| g == capabilities::SESSION_RETENTION))
            {
                let mut policy = json!({"keep":"forever","archive_after_days":0,"backup":false,"request_dumps":false});
                if let Ok(Reply::Response(head)) = route.request(ops::SESSION_HEAD, json!({})).await
                {
                    let current = &head["retention_policy"];
                    if head["retention_state"]["source"] == "starter" && current.is_object() {
                        policy = current.clone();
                    } else if current["backup"].is_boolean() {
                        // A runner may have chosen the storage when it made the
                        // session, and then refuses another `backup` (§9.14).
                        policy["backup"] = current["backup"].clone();
                    }
                }
                params["retention_policy"] = policy;
            }
        }
    }
    Ok(params)
}

pub async fn request<R: RunnerRoute>(
    route: &R,
    method: &str,
    params: Value,
) -> Result<Reply, String> {
    route
        .request(method, params)
        .await
        .map_err(|e| format!("{method}: the route failed: {}", e.message))
}

pub fn expect_ok(what: &str, reply: Reply) -> Result<Value, String> {
    match reply {
        Reply::Response(body) => Ok(body),
        Reply::Error(error) => Err(format!(
            "{what} was refused {} {:?}: {}",
            error.code, error.detail, error.message
        )),
    }
}

pub fn expect_error(what: &str, reply: Reply) -> Result<ErrorBody, String> {
    match reply {
        Reply::Error(error) => Ok(error),
        Reply::Response(body) => Err(format!("{what} was answered {body}, not refused")),
    }
}

pub fn decode<T: serde::de::DeserializeOwned>(what: &str, body: Value) -> Result<T, String> {
    serde_json::from_value(body.clone())
        .map_err(|e| format!("{what} answer {body} does not decode: {e}"))
}

pub fn expect_code(what: &str, error: &ErrorBody, code: &str) -> Result<(), String> {
    if error.code == code {
        Ok(())
    } else {
        Err(format!(
            "{what} was refused {} {:?}, not {code}",
            error.code, error.detail
        ))
    }
}

/// Check that a refusal has the error code `code` and names `field` as its
/// `detail.field`, as `invalid_params` and `send_id_reuse` refusals do.
pub fn expect_field(what: &str, error: &ErrorBody, code: &str, field: &str) -> Result<(), String> {
    if error.code == code
        && errors::refused_field(&error.code, error.detail.as_ref()) == Some(field)
    {
        Ok(())
    } else {
        Err(format!(
            "{what} was refused {} {:?}, not {code} {{field: \"{field}\"}}",
            error.code, error.detail
        ))
    }
}

pub fn request_params(request: &ReadRequest) -> Value {
    serde_json::to_value(request).expect("a read request serializes")
}

pub async fn read<R: RunnerRoute>(route: &R, request: &ReadRequest) -> Result<ReadPage, String> {
    let body = expect_ok(
        "session.read",
        call(route, ops::SESSION_READ, request_params(request)).await?,
    )?;
    decode("session.read", body)
}

pub async fn read_refusal<R: RunnerRoute>(
    route: &R,
    what: &str,
    request: &ReadRequest,
) -> Result<ErrorBody, String> {
    expect_error(
        what,
        call(route, ops::SESSION_READ, request_params(request)).await?,
    )
}

/// `session.head`, with the shared head metadata checks.
pub async fn head<R: RunnerRoute>(route: &R) -> Result<HeadMeta, String> {
    let body = expect_ok(
        "session.head",
        call(route, ops::SESSION_HEAD, json!({})).await?,
    )?;
    checked_head(body)
}

/// Decode a `session.head` answer and check its cross-field constraints.
pub fn checked_head(body: Value) -> Result<HeadMeta, String> {
    let head: HeadMeta = decode("session.head", body.clone())?;
    if !head.incarnation_valid() {
        return Err(format!(
            "session.head incarnation is not an opaque 1–128-byte string: {body}"
        ));
    }
    if !head.snapshot_consistent() {
        return Err(format!(
            "session.head answered {body}, inconsistent record identity, ordinal bounds or marker metadata"
        ));
    }
    if body.get("model").is_some_and(|model| {
        model.get("variant").is_some() && model.get("default_variant").is_some()
    }) {
        return Err("session.head.model includes both variant and default_variant".into());
    }
    if let Some(backup) = &head.backup {
        backup
            .check()
            .map_err(|error| format!("invalid session.head.backup: {error}"))?;
        if let Some(unknown) = body["backup"].as_object().and_then(|members| {
            members
                .keys()
                .find(|name| !["state", "since_ms", "causes"].contains(&name.as_str()))
        }) {
            return Err(format!(
                "session.head.backup has an unknown member {unknown}"
            ));
        }
    }
    if let Some(fallback) = &head.fallback {
        fallback
            .check()
            .map_err(|error| format!("invalid session.head.fallback: {error}"))?;
        // Readers ignore unknown members, so only this check keeps a producer
        // from sending members the contract doesn't define.
        const MEMBERS: &[&str] = &[
            "requested",
            "answered",
            "since_ms",
            "until",
            "until_ms",
            "category",
            "remaining_replies",
        ];
        if let Some(unknown) = body["fallback"]
            .as_object()
            .and_then(|members| members.keys().find(|key| !MEMBERS.contains(&key.as_str())))
        {
            return Err(format!(
                "session.head.fallback has unknown member `{unknown}`"
            ));
        }
    } else if body.get("fallback").is_some() {
        return Err("session.head.fallback must be an object when present".into());
    }
    if let Some(waiting) = &head.waiting_send {
        if !waiting.well_formed() {
            return Err(format!(
                "session.head.waiting_send is not well formed: {waiting:?}"
            ));
        }
    } else if body
        .get("waiting_send")
        .is_some_and(|value| !value.is_null())
    {
        return Err("session.head.waiting_send must be an object when present".into());
    }
    Ok(head)
}

/// The recorded selection, excluding any reasoning effort inferred from the catalog.
pub(crate) fn head_model_selection(model: &HeadModel) -> (&str, &str, Option<&str>) {
    (&model.provider, &model.model, model.variant.as_deref())
}

/// Every entry on the active path, from ordinal 1, including below a model
/// marker. The head's first_ordinal limits model input, never these reads.
pub async fn read_all<R: RunnerRoute>(
    route: &R,
) -> Result<(Vec<ReadPage>, Vec<ReadMessage>), String> {
    let mut pages = Vec::new();
    let mut messages: Vec<ReadMessage> = Vec::new();
    let mut from = 1;
    for _ in 0..MAX_PAGES {
        let page = read(route, &ReadRequest::range(from)).await?;
        messages.extend(page.messages.iter().cloned());
        let next = page.next_from_ordinal;
        let empty = page.messages.is_empty();
        pages.push(page);
        match next {
            None => return Ok((pages, messages)),
            Some(_) if empty => {
                return Err(format!(
                    "a range read from {from} answered no message but next_from_ordinal {next:?}"
                ))
            }
            Some(next) if next <= from => {
                return Err(format!(
                    "a range read from {from} answered next_from_ordinal {next}, which does not move forward"
                ))
            }
            Some(next) => from = next,
        }
    }
    Err(format!(
        "the transcript did not end within {MAX_PAGES} pages"
    ))
}

/// The ordinals and mids of `messages` are each used once.
pub fn check_unique(what: &str, messages: &[ReadMessage]) -> Result<(), String> {
    let mut ordinals = BTreeSet::new();
    let mut mids = BTreeSet::new();
    for message in messages {
        if !ordinals.insert(message.ordinal) {
            return Err(format!("{what}: ordinal {} is used twice", message.ordinal));
        }
        if !mids.insert(message.mid.as_str()) {
            return Err(format!("{what}: mid {} is used twice", message.mid));
        }
    }
    Ok(())
}

/// How many messages hold `marker` somewhere in their body.
pub fn holding(messages: &[ReadMessage], marker: &str) -> usize {
    messages
        .iter()
        .filter(|message| message.message.to_string().contains(marker))
        .count()
}

pub async fn run_result<R: RunnerRoute>(route: &R, run_id: &str) -> Result<RunResult, String> {
    let params = serde_json::to_value(RunResultRequest::new(run_id)).expect("serializes");
    let body = expect_ok("run.result", call(route, ops::RUN_RESULT, params).await?)?;
    let result: RunResult = decode("run.result", body.clone())?;
    if !result.final_message_consistent() {
        return Err(format!(
            "run.result answered {body}, whose final_message disagrees with its state"
        ));
    }
    Ok(result)
}

/// The `session.send` params: the subject's fields for the session, then
/// the role's.
pub fn send_params<S: LlmRunnerSubject>(
    subject: &S,
    session: &str,
    first: bool,
    prompt: &str,
    send_id: &str,
    delivery: Option<&str>,
) -> Value {
    let mut params: Map<String, Value> = subject.send_fields(session, first);
    params.insert("prompt".into(), json!(prompt));
    params.insert("send_id".into(), json!(send_id));
    if let Some(delivery) = delivery {
        params.insert("delivery".into(), json!(delivery));
    }
    Value::Object(params)
}

/// Find the run started by a send into a fresh session without waiting for
/// it to end. Without `send_status`, the session has no older run to confuse
/// with the newest one on the transcript.
pub async fn wait_send_run<S: LlmRunnerSubject>(
    subject: &S,
    route: &S::Route,
    declared: &BTreeSet<Capability>,
    send_id: &str,
    reply: &SendReply,
) -> Result<String, String>
where
    S::Route: RunnerRoute,
{
    wait_send_run_after(subject, route, declared, send_id, reply, None).await
}

pub async fn send_status<R: RunnerRoute>(route: &R, send_id: &str) -> Result<SendReply, String> {
    let params = serde_json::to_value(SendStatusRequest::new(send_id)).expect("serializes");
    let operation = format!("session.send_status of {send_id}");
    let body = expect_ok(
        &operation,
        call(route, ops::SESSION_SEND_STATUS, params).await?,
    )?;
    decode(&operation, body)
}

/// Find the run named by the send reply or by its status, without using head.
pub async fn require_send_run<S: LlmRunnerSubject>(
    subject: &S,
    route: &S::Route,
    declared: &BTreeSet<Capability>,
    send_id: &str,
    reply: &SendReply,
) -> Result<String, String>
where
    S::Route: RunnerRoute,
{
    if reply.run_id.is_none() && !declared.contains(&Capability::SendStatus) {
        return Err(
            "session.send omitted run_id and the runner does not declare send_status".into(),
        );
    }
    wait_send_run(subject, route, declared, send_id, reply).await
}

/// [`wait_send_run`] for a session that already ran: `before` is its
/// previous run. A send answered `pending` (a queued send, §9) is followed
/// with `session.send_status` when declared; otherwise the run is read from
/// the session itself, skipping `before`, so the older run is never taken for
/// this send's run.
pub async fn wait_send_run_after<S: LlmRunnerSubject>(
    subject: &S,
    route: &S::Route,
    declared: &BTreeSet<Capability>,
    send_id: &str,
    reply: &SendReply,
    before: Option<&str>,
) -> Result<String, String>
where
    S::Route: RunnerRoute,
{
    if let Some(run_id) = &reply.run_id {
        return Ok(run_id.clone());
    }
    for _ in 0..MAX_POLLS {
        let run_id = if declared.contains(&Capability::SendStatus) {
            send_status(route, send_id).await?.run_id
        } else if declared.contains(&Capability::TranscriptReads) {
            head(route)
                .await?
                .last_run_state
                .map(|last| last.run_id)
                .filter(|id| Some(id.as_str()) != before)
        } else {
            newest_attributed_run(route, before).await?
        };
        if let Some(run_id) = run_id {
            return Ok(run_id);
        }
        subject.pause().await;
    }
    Err(format!(
        "no run found for send {send_id} within {MAX_POLLS} polls"
    ))
}

async fn newest_attributed_run<R: RunnerRoute>(
    route: &R,
    before: Option<&str>,
) -> Result<Option<String>, String> {
    Ok(read(route, &ReadRequest::tail())
        .await?
        .messages
        .into_iter()
        .rev()
        .filter_map(|m| m.run.map(|run| run.run_id))
        .find(|id| Some(id.as_str()) != before))
}

/// The run the suite waited for, once it has a terminal state.
#[derive(Clone, Debug)]
pub struct RunEnd {
    pub run_id: String,
}

/// Wait until the run a send started has a terminal state. `reply` is the
/// send's reply; when it names no run, the run is the first one whose id is
/// not `before`. Observed through `session.head` when `transcript_reads` is
/// declared, otherwise through `run.result` and the run attribution on
/// `session.read` (both in `run_ops`).
pub async fn wait_run_end<S: LlmRunnerSubject>(
    subject: &S,
    route: &S::Route,
    declared: &BTreeSet<Capability>,
    before: Option<&str>,
    reply: &SendReply,
) -> Result<RunEnd, String>
where
    S::Route: RunnerRoute,
{
    let ours = |run_id: &str| match &reply.run_id {
        Some(id) => id == run_id,
        None => Some(run_id) != before,
    };
    for _ in 0..MAX_POLLS {
        if declared.contains(&Capability::TranscriptReads) {
            let head = head(route).await?;
            if let Some(last) = head.last_run_state {
                if ours(&last.run_id) && RunState::parse(&last.state).is_terminal() {
                    return Ok(RunEnd {
                        run_id: last.run_id,
                    });
                }
            }
        } else if declared.contains(&Capability::RunOps) {
            let run_id = match &reply.run_id {
                Some(id) => Some(id.clone()),
                None => newest_attributed_run(route, before).await?,
            };
            if let Some(run_id) = run_id {
                let result = run_result(route, &run_id).await?;
                if result.run_state().is_terminal() {
                    return Ok(RunEnd { run_id });
                }
            }
        } else {
            return Err(
                "the suite cannot observe a run without transcript_reads or run_ops".into(),
            );
        }
        subject.pause().await;
    }
    Err(format!("the run did not end within {MAX_POLLS} polls"))
}

/// Whether `key` is a well-formed `call_key`: 1 to 256 bytes, every byte
/// printable ASCII from 0x21 to 0x7E (the bounds the role takes from
/// `tool-provider/v1`).
pub fn call_key_well_formed(key: &str) -> bool {
    (1..=256).contains(&key.len()) && key.bytes().all(|b| (0x21..=0x7E).contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cortexkit_role_llm_runner::{
        run::{RunError, RunStatus},
        subscribe::SubscribeEvent,
    };

    fn run_error(cause: Option<&str>) -> Value {
        let mut error = json!({
            "class": "permanent",
            "message": "request refused",
            "provider_code": "request_invalid"
        });
        if let Some(cause) = cause {
            error["cause"] = json!(cause);
        }
        error
    }

    #[test]
    fn run_error_cause_status_decode_accepts_unknown_and_absent() {
        for cause in [Some("future_cause"), None] {
            let body = json!({"state": "error", "error": run_error(cause)});
            let status: RunStatus = decode("run.status", body.clone()).unwrap();
            assert_eq!(status.error.as_ref().unwrap().cause.as_deref(), cause);
            assert_eq!(serde_json::to_value(status).unwrap(), body);
        }
    }

    #[test]
    fn run_error_cause_result_decode_accepts_unknown_and_absent() {
        for cause in [Some("future_cause"), None] {
            let body = json!({"run_id": "run-1", "state": "error", "error": run_error(cause)});
            let result: RunResult = decode("run.result", body.clone()).unwrap();
            assert_eq!(result.error.as_ref().unwrap().cause.as_deref(), cause);
            assert_eq!(serde_json::to_value(result).unwrap(), body);
        }
    }

    #[test]
    fn run_error_cause_subscribe_decode_accepts_unknown_and_absent() {
        for cause in [Some("future_cause"), None] {
            let body = json!({
                "kind": "control", "cursor": {"wal_seq": 1},
                "event": "error", "run_id": "run-1", "error": run_error(cause)
            });
            let event: SubscribeEvent = decode("session.subscribe", body.clone()).unwrap();
            assert_eq!(event.body["error"], body["error"]);
            let error: RunError = decode("control error", event.body["error"].clone()).unwrap();
            assert_eq!(error.cause.as_deref(), cause);
            assert_eq!(serde_json::to_value(event).unwrap(), body);
        }
    }
}
