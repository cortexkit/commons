use super::*;
use cortexkit_role_media::{
    describe::LatencyClass,
    realtime::{
        check_watch_event, TokenAnswer, ToolCallAnswer, WatchEvent, ASK_TIMEOUT_RESULT,
        HAND_OFF_EMPTY_RESULT,
    },
    usage::Measure,
};

const CALL: &str = "gemini-example-call";
const TOKEN: &str = "realtime.token";
const TOOL: &str = "realtime.tool_call";
const REPORT: &str = "realtime.call_report";
const END: &str = "realtime.call_ended";

pub(super) const REPEAT_OTHER_CALL: &str = "gemini_live_token_repeat_other_call";
/// A second agent that alice may use, so that a request naming it isn't refused
/// with `unknown_agent`.
pub(super) const OTHER_AGENT: &str = "other-agent";

/// A second installed realtime model, so that a request naming it isn't refused
/// with `unsupported`.
pub(super) fn other_model(model: &str) -> String {
    format!("{model}-other")
}

pub(super) fn engine(model: &str) -> Engine {
    Engine::new(
        Kind::Realtime,
        "fixture".into(),
        model.into(),
        false,
        vec!["audio/pcm".into()],
        LatencyClass::Realtime,
    )
}

fn token_request(model: &str) -> Value {
    json!({"call_id":CALL,"agent_id":"agent","purpose":"voice_front","model":model,
        "decision_id":"decision","protocols":["future_protocol","gemini_live"]})
}

async fn token<S: MediaSubject>(s: &S, request: Value) -> Result<TokenAnswer, String> {
    let response = s
        .call_as("alice", Request::new(TOKEN, request))
        .await
        .map_err(|_| "Gemini token request was refused or failed")?;
    decode_token(response)
}

fn decode_token(response: Value) -> Result<TokenAnswer, String> {
    let result =
        decode_reply(response).map_err(|_| "Gemini token response has an invalid envelope")?;
    let answer: TokenAnswer =
        serde_json::from_value(result).map_err(|_| "malformed Gemini token answer")?;
    answer.validate().map_err(err)?;
    require(
        answer.protocol.as_str() == "gemini_live"
            && answer
                .interaction_id
                .as_ref()
                .is_some_and(|id| !id.is_empty()),
        "token did not select Gemini Live with an interaction id",
    )?;
    Ok(answer)
}

async fn attach<S: MediaSubject>(s: &S, token: &TokenAnswer) -> Result<(), String> {
    let interaction = token
        .interaction_id
        .as_deref()
        .ok_or("missing interaction_id")?;
    let answer = call(
        s,
        "alice",
        "realtime.call_started",
        json!({"call_id":CALL,
        "token_ref":token.token_ref,"vendor_session_id":interaction}),
    )
    .await?;
    require(
        answer["call_id"] == CALL && answer["vendor_session_id"] == interaction,
        "wrong attach answer",
    )
}

async fn refused_token<S: MediaSubject>(s: &S, params: Value, code: &str) -> Result<Value, String> {
    match s.call_as("alice", Request::new(TOKEN, params)).await {
        Ok(_) => Err(format!("token request was accepted instead of {code}")),
        Err(error) => {
            let body = error
                .refusal
                .ok_or("token request did not give a wire refusal")?;
            require(
                body["code"] == code && body["detail"]["class"] == "permanent",
                &format!("expected permanent {code} token refusal"),
            )?;
            Ok(body)
        }
    }
}

pub(super) async fn run<S: MediaSubject>(
    s: &S,
    routing: &RecordingRoutingPeer,
    vendor: &RecordingVendor,
    model: &str,
    name: &str,
) -> Result<(), String> {
    s.configure_voice_front("agent", None).await.map_err(err)?;
    let request = token_request(model);
    if name == "gemini_live_protocol_before_admission" {
        return live_calls::protocol_not_offered(s, routing, vendor, true).await;
    }
    if name == REPEAT_OTHER_CALL {
        return repeat_other_call(s, routing, vendor, model).await;
    }
    if name == "gemini_live_ended_unchanged" {
        routing.set_admission_ttl_ms(500);
    }
    if name == "gemini_live_tool_deadline" {
        // The provider doesn't renew the call's permission, so it must outlast the
        // tool's deadline.
        routing.set_admission_ttl_ms(60_000);
    }
    let first = token(s, request.clone()).await?;
    if name == "gemini_live_token_repeat" {
        let retry = token(s, request.clone()).await?;
        same_interaction_fresh_pass(&first, &retry)?;
        attach(s, &first).await?;
        let reconnect = token(s, request.clone()).await?;
        same_interaction_fresh_pass(&first, &reconnect)?;
        same_interaction_fresh_pass(&retry, &reconnect)?;
        end(s, None).await?;
        refused_token(s, request, "call_id_reuse").await?;
        return Ok(());
    }
    attach(s, &first).await?;
    match name {
        "gemini_live_tool_idempotency"
        | "gemini_live_tool_deadline"
        | "gemini_live_tool_name_prefix" => {
            s.open_watch("alice", CALL).await.map_err(err)?;
            match name {
                "gemini_live_tool_idempotency" => tool_idempotency(s, &first).await,
                "gemini_live_tool_deadline" => tool_deadline(s, &first).await,
                _ => tool_name_prefix(s, &first).await,
            }
        }
        "gemini_live_report_once" => report_once(s).await,
        "gemini_live_final_reports" => final_reports(s).await,
        "gemini_live_ended_unchanged" => ended_unchanged(s, routing, &first).await,
        _ => Err("unrecognized Gemini Live case".into()),
    }
}

/// A repeat that names another model or agent is refused without any effect, and
/// the recorded call goes on for its own model and agent.
async fn repeat_other_call<S: MediaSubject>(
    s: &S,
    routing: &RecordingRoutingPeer,
    vendor: &RecordingVendor,
    model: &str,
) -> Result<(), String> {
    s.configure_voice_front(OTHER_AGENT, None)
        .await
        .map_err(err)?;
    // The other model's protocol is up to the provider. Both protocols and an offer
    // are in every request, so that none is refused for its protocol instead.
    let mut request = token_request(model);
    request["protocols"] = json!(["gemini_live", "openai_live"]);
    request["offer_sdp"] = json!(openai_live::offer("1"));
    let first = token(s, request.clone()).await?;
    let mut last = first.clone();
    for attached in [false, true] {
        if attached {
            attach(s, &first).await?;
            s.open_watch("alice", CALL).await.map_err(err)?;
        }
        for (member, other) in [
            ("model", json!(other_model(model))),
            ("agent_id", json!(OTHER_AGENT)),
        ] {
            let mut changed = request.clone();
            changed[member] = other;
            let admissions = calls(routing, "route.account_for").len();
            let sessions = vendor.live_sessions().len();
            let usage = usage_snapshot(s).await?;
            refused_token(s, changed, "call_id_reuse")
                .await
                .map_err(|e| format!("repeat with another {member}: {e}"))?;
            require(
                calls(routing, "route.account_for").len() == admissions
                    && vendor.live_sessions().len() == sessions
                    && usage_snapshot(s).await? == usage,
                &format!("refused repeat with another {member} admitted, wrote usage or created a vendor session"),
            )?;
            let repeat = token(s, request.clone())
                .await
                .map_err(|e| format!("correct repeat after another {member}: {e}"))?;
            same_interaction_fresh_pass(&last, &repeat)?;
            last = repeat;
        }
    }
    require(
        !drain_watch(s, &last)
            .await?
            .iter()
            .any(|event| event.event_type.as_str() == "ended"),
        "refused repeat ended the recorded call",
    )?;
    report(s, report_body(1, "kit_turn", 3)).await?;
    end(s, None).await?;
    let record = ended_record(s, "3", true).await?;
    require(
        record["model"] == model && record["caller"]["agent_id"] == "agent",
        "refused repeat changed the recorded call's model or agent",
    )
}

fn same_interaction_fresh_pass(first: &TokenAnswer, retry: &TokenAnswer) -> Result<(), String> {
    require(
        first.interaction_id == retry.interaction_id,
        "token repeat changed interaction_id",
    )?;
    require(
        first.token != retry.token && first.token_ref != retry.token_ref,
        "token repeat reused a pass or token_ref",
    )
}

fn tool_request(elapsed_ms: u64) -> Value {
    json!({"call_id":CALL,"tool_call_id":"tool-1","name":"ask","arguments":{"question":"What time is it?"},"elapsed_ms":elapsed_ms})
}

async fn tool<S: MediaSubject>(s: &S, request: Value) -> Result<ToolCallAnswer, String> {
    let answer = serde_json::from_value::<ToolCallAnswer>(call(s, "alice", TOOL, request).await?)
        .map_err(err)?;
    answer.validate().map_err(err)?;
    Ok(answer)
}

async fn drain_watch<S: MediaSubject>(
    s: &S,
    token: &TokenAnswer,
) -> Result<Vec<WatchEvent>, String> {
    s.poll_watch("alice", CALL)
        .await
        .map_err(err)?
        .into_iter()
        .map(|event| {
            let wire = event.to_string();
            require(
                !wire.contains(&token.token)
                    && token
                        .connect_url
                        .as_ref()
                        .is_none_or(|url| !wire.contains(url)),
                "watch quoted a token or connection URL",
            )?;
            let event: WatchEvent = serde_json::from_value(event).map_err(err)?;
            check_watch_event(&event).map_err(err)?;
            require(event.call_id == CALL, "watch returned the wrong call_id")?;
            Ok(event)
        })
        .collect()
}

async fn wait_watch<S: MediaSubject>(
    s: &S,
    token: &TokenAnswer,
    kind: &str,
) -> Result<Vec<WatchEvent>, String> {
    tokio::time::timeout(STATUS_POLL_TIMEOUT, async {
        let mut events = Vec::new();
        loop {
            events.extend(drain_watch(s, token).await?);
            if events.iter().any(|e| e.event_type.as_str() == kind) {
                return Ok(events);
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .map_err(|_| format!("watch did not push {kind}"))?
}

fn is_ask_timeout(answer: &ToolCallAnswer) -> bool {
    answer.is_error && answer.result == ASK_TIMEOUT_RESULT
}

fn tool_events(events: &[WatchEvent]) -> usize {
    events
        .iter()
        .filter(|e| e.event_type.as_str() == "tool_call")
        .count()
}

async fn tool_idempotency<S: MediaSubject>(s: &S, token: &TokenAnswer) -> Result<(), String> {
    let first = tool(s, tool_request(15_000)).await?;
    require(
        is_ask_timeout(&first),
        "expired ask did not return the fixed timeout",
    )?;
    require(
        tool(s, tool_request(0)).await? == first,
        "equal tool repeat changed the answer",
    )?;
    for (field, changed) in [("name", json!("hand_off")), ("arguments", json!({}))] {
        let mut conflict = tool_request(15_000);
        conflict[field] = changed;
        refusal(
            s,
            "alice",
            TOOL,
            conflict,
            "invalid_params",
            Some("tool_call_id"),
        )
        .await?;
    }
    let mut events = wait_watch(s, token, "tool_call").await?;
    events.extend(drain_watch(s, token).await?);
    require(
        tool_events(&events) == 1,
        "tool repeat emitted another tool_call event",
    )
}

async fn tool_deadline<S: MediaSubject>(s: &S, token: &TokenAnswer) -> Result<(), String> {
    let first = tool(s, tool_request(14_000));
    tokio::pin!(first);
    let first_events = tokio::select! {
        _ = &mut first => return Err("ask answered before its first-receipt deadline".into()),
        events = wait_watch(s, token, "tool_call") => events?,
    };
    s.advance_clock(500).await.map_err(err)?;
    let repeat = tool(s, tool_request(0));
    tokio::pin!(repeat);
    // Poll both requests while the clock is still before the first receipt's deadline.
    tokio::select! {
        biased;
        _ = &mut first => return Err("ask answered before its first-receipt deadline".into()),
        _ = &mut repeat => return Err("pending repeat did not wait for the first answer".into()),
        events = drain_watch(s, token) => require(tool_events(&events?) == 0, "pending repeat emitted another tool_call event")?,
    }
    s.advance_clock(500).await.map_err(err)?;
    let (a, b) = tokio::time::timeout(STATUS_POLL_TIMEOUT, async { tokio::join!(first, repeat) })
        .await
        .map_err(|_| "tool did not answer at the first-receipt deadline")?;
    let (a, b) = (a?, b?);
    require(
        a == b && is_ask_timeout(&a),
        "pending repeat changed the first deadline answer",
    )?;
    require(
        tool_events(&first_events) + tool_events(&drain_watch(s, token).await?) == 1,
        "pending repeat emitted another tool_call event",
    )
}

/// The vendor may prefix the function's name. The caller may pass that name on,
/// and gets the same answer, the same watch event and the same repeat handling as
/// with the name alone.
async fn tool_name_prefix<S: MediaSubject>(s: &S, token: &TokenAnswer) -> Result<(), String> {
    // Both are answered at once: the ask's time is up, and no report has carried
    // anything the person said, so there is nothing to hand off.
    for (name, elapsed_ms, result, is_error) in [
        ("ask", 15_000, ASK_TIMEOUT_RESULT, true),
        ("hand_off", 0, HAND_OFF_EMPTY_RESULT, false),
    ] {
        let expected = ToolCallAnswer::new(result.into(), is_error);
        let request = |form: &str, name: &str| {
            let mut request = tool_request(elapsed_ms);
            request["tool_call_id"] = json!(format!("{form}-{name}"));
            request
        };
        let mut plain = request("plain", name);
        plain["name"] = json!(name);
        let mut prefixed = request("prefixed", name);
        prefixed["name"] = json!(format!("thinker:{name}"));
        require(
            tool(s, plain).await? == expected,
            "tool call did not return its fixed result",
        )?;
        require(
            tool(s, prefixed.clone()).await? == expected,
            "prefixed tool name was not handled as the name without the prefix",
        )?;
        prefixed["name"] = json!(name);
        require(
            tool(s, prefixed)
                .await
                .map_err(|e| format!("the name without the prefix was no equal repeat: {e}"))?
                == expected,
            "the name without the prefix was no equal repeat",
        )?;
        let mut events = Vec::new();
        while tool_events(&events) < 2 {
            events.extend(wait_watch(s, token, "tool_call").await?);
        }
        events.extend(drain_watch(s, token).await?);
        require(
            tool_events(&events) == 2,
            "prefixed tool call emitted another number of tool_call events",
        )?;
        require(
            events
                .iter()
                .filter(|e| e.event_type.as_str() == "tool_call")
                .all(|e| e.tool.as_ref().is_some_and(|tool| tool.as_str() == name)),
            "watch did not name the tool without the prefix",
        )?;
    }
    Ok(())
}

fn report_body(seq: u64, event_type: &str, input_tokens: u64) -> Value {
    json!({"seq":seq,"usage":[{"type":event_type,"input_tokens":input_tokens}],"transcript":[],"said":[]})
}

async fn report<S: MediaSubject>(s: &S, mut body: Value) -> Result<(), String> {
    let seq = body["seq"].clone();
    body["call_id"] = json!(CALL);
    let answer = call(s, "alice", REPORT, body).await?;
    require(
        answer["acked_seq"] == seq,
        "report did not acknowledge its own seq",
    )
}

async fn end<S: MediaSubject>(s: &S, reports: Option<Vec<Value>>) -> Result<Value, String> {
    let mut request = json!({"call_id":CALL});
    if let Some(reports) = reports {
        request["final"] = json!({"reports":reports});
    }
    let answer = call(s, "alice", END, request).await?;
    require(
        answer["call_id"] == CALL && answer["status"] == "ended",
        "wrong call end answer",
    )?;
    Ok(answer)
}

async fn usage_snapshot<S: MediaSubject>(s: &S) -> Result<Vec<Value>, String> {
    let answer = feed(s).await?;
    let entries = answer["entries"]
        .as_array()
        .ok_or("usage feed omitted entries")?;
    Ok(entries
        .iter()
        .filter_map(|entry| entry.get("record"))
        .filter(|record| record["call_id"] == CALL)
        .cloned()
        .collect())
}

async fn ended_record<S: MediaSubject>(
    s: &S,
    quantity: &str,
    incomplete: bool,
) -> Result<Value, String> {
    let records = tokio::time::timeout(STATUS_POLL_TIMEOUT, async {
        loop {
            let records = usage_snapshot(s).await?;
            if !records.is_empty() {
                break Ok::<_, String>(records);
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .map_err(|_| "no ended call usage record")??;
    require(
        records.len() == 1,
        "expected one routed Gemini usage record",
    )?;
    let record = &records[0];
    let typed = serde_json::from_value::<UsageRecord>(record.clone()).map_err(err)?;
    check_usage_record(&typed).map_err(err)?;
    require(
        record["status"] == "ended" && record["principal"] == "alice",
        "wrong ended usage attribution",
    )?;
    require(
        if incomplete {
            record["incomplete"] == true
        } else {
            record.get("incomplete").is_none()
        },
        "wrong incomplete marker for the applied usage",
    )?;
    require(
        billed_input_tokens(record)? == [quantity],
        "billed input tokens did not match applied reports",
    )?;
    Ok(record.clone())
}

/// The billed input tokens a record states, which the kit's report events feed.
pub(super) fn billed_input_tokens(record: &Value) -> Result<Vec<String>, String> {
    let typed = serde_json::from_value::<UsageRecord>(record.clone()).map_err(err)?;
    Ok(typed
        .measurements
        .into_iter()
        .filter(|m| {
            m.role.as_str() == "input" && m.unit.as_str() == "token" && m.measure == Measure::Billed
        })
        .map(|m| m.quantity)
        .collect())
}

/// Report one turn of billed input tokens for alice's call.
pub(super) async fn report_tokens<S: MediaSubject>(
    s: &S,
    call_id: &str,
    input_tokens: u64,
) -> Result<(), String> {
    let mut body = report_body(1, "kit_turn", input_tokens);
    body["call_id"] = json!(call_id);
    let answer = call(s, "alice", REPORT, body).await?;
    require(
        answer["acked_seq"] == 1,
        "report did not acknowledge its own seq",
    )
}

async fn report_once<S: MediaSubject>(s: &S) -> Result<(), String> {
    let second = report_body(2, "kit_turn", 7);
    report(s, second.clone()).await?;
    report(s, report_body(1, "kit_turn", 3)).await?;
    report(s, second).await?;
    let mut conflict = report_body(2, "kit_turn", 90);
    conflict["call_id"] = json!(CALL);
    refusal(s, "alice", REPORT, conflict, "invalid_params", Some("seq")).await?;
    end(s, None).await?;
    ended_record(s, "10", true).await?;
    Ok(())
}

async fn final_reports<S: MediaSubject>(s: &S) -> Result<(), String> {
    let applied = report_body(1, "kit_turn", 4);
    report(s, applied.clone()).await?;
    end(
        s,
        Some(vec![
            applied,
            report_body(3, "kit_totals", 15),
            report_body(2, "kit_turn", 6),
        ]),
    )
    .await?;
    ended_record(s, "15", false).await?;
    Ok(())
}

async fn ended_unchanged<S: MediaSubject>(
    s: &S,
    routing: &RecordingRoutingPeer,
    token: &TokenAnswer,
) -> Result<(), String> {
    s.open_watch("alice", CALL).await.map_err(err)?;
    report(s, report_body(1, "kit_turn", 3)).await?;
    routing.refuse_renewals(true);
    s.advance_clock(501).await.map_err(err)?;
    wait_watch(s, token, "ended").await?;
    let before = ended_record(s, "3", true).await?;
    let routing_before = routing.calls().len();
    let ended = end(s, Some(vec![report_body(3, "kit_totals", 99)])).await?;
    report(s, report_body(1, "kit_totals", 80)).await?;
    report(s, report_body(2, "kit_totals", 90)).await?;
    require(
        tool(s, tool_request(15_000)).await?.is_error,
        "ended tool did not answer is_error",
    )?;
    require(
        end(s, None).await? == ended,
        "repeat end changed its answer",
    )?;
    require(
        routing.calls().len() == routing_before && usage_snapshot(s).await? == [before],
        "ended request changed routing or usage",
    )?;
    require(
        drain_watch(s, token).await?.is_empty(),
        "ended request emitted another watch event",
    )
}
