use super::*;
use cortexkit_role_media::{
    realtime::{check_watch_event, TokenAnswer, WatchEvent},
    usage::{Measure, Source, UsageStatus},
};

const CALL: &str = "openai-live-example-call";
const SECOND_CALL: &str = "openai-live-second-call";
const OTHER_CALL: &str = "openai-live-other-protocol-call";
/// A realtime model on the default `openai_realtime` protocol, for the
/// cross-protocol case.
const OTHER_MODEL: &str = "realtime-a";
const TOKEN: &str = "realtime.token";
const END: &str = "realtime.call_ended";

pub(super) fn engines(model: &str) -> Vec<Engine> {
    let mut engines = vec![gemini_live::engine(model)];
    if model != OTHER_MODEL {
        engines.push(gemini_live::engine(OTHER_MODEL));
    }
    engines
}

/// A complete synthetic WebRTC offer. Its only address is from the
/// documentation range 192.0.2.0/24; `tag` makes offers differ.
pub(super) fn offer(tag: &str) -> String {
    format!(
        "v=0\r\no=- {tag} 1 IN IP4 192.0.2.1\r\ns=kit-offer\r\nt=0 0\r\n\
         m=audio 9 UDP/TLS/RTP/SAVPF 111\r\nc=IN IP4 192.0.2.1\r\n\
         a=candidate:1 1 udp 1 192.0.2.1 9 typ host\r\na=end-of-candidates\r\n"
    )
}

fn token_request(call_id: &str, model: &str, offer: Option<&str>) -> Value {
    let mut request = json!({"call_id":call_id,"agent_id":"agent","purpose":"voice_front",
        "model":model,"decision_id":"decision","protocols":["openai_realtime","openai_live"]});
    if let Some(offer) = offer {
        request["offer_sdp"] = json!(offer);
    }
    request
}

/// Request an `openai_live` token and check the answer, including that it names
/// a vendor session the provider created from this very offer.
async fn live_token<S: MediaSubject>(
    s: &S,
    vendor: &RecordingVendor,
    model: &str,
    call_id: &str,
    offer: &str,
) -> Result<TokenAnswer, String> {
    let body = call(
        s,
        "alice",
        TOKEN,
        token_request(call_id, model, Some(offer)),
    )
    .await?;
    require(
        body.get("token").is_none() && body.get("token_ref").is_none(),
        "openai_live answer carried token or token_ref",
    )?;
    let answer: TokenAnswer =
        serde_json::from_value(body).map_err(|_| "malformed openai_live token answer")?;
    answer.validate().map_err(err)?;
    require(
        answer
            .protocol
            .as_ref()
            .is_some_and(|p| p.as_str() == "openai_live"),
        "token did not select openai_live",
    )?;
    let session = vendor
        .live_sessions()
        .into_iter()
        .find(|session| Some(&session.vendor_session_id) == answer.vendor_session_id.as_ref())
        .ok_or("answer named no vendor session the provider created")?;
    require(
        session.offer_sha256 == sha256(offer.as_bytes()),
        "vendor session was not created from the caller's offer",
    )?;
    Ok(answer)
}

async fn end<S: MediaSubject>(s: &S, call_id: &str, video_ms: Option<u64>) -> Result<(), String> {
    let mut request = json!({"call_id":call_id});
    if let Some(video_ms) = video_ms {
        request["video_ms"] = json!(video_ms);
    }
    let answer = call(s, "alice", END, request).await?;
    require(
        answer["call_id"] == call_id && answer["status"] == "ended",
        "wrong call end answer",
    )
}

async fn call_records<S: MediaSubject>(s: &S, call_id: &str) -> Result<Vec<Value>, String> {
    let answer = feed(s).await?;
    Ok(answer["entries"]
        .as_array()
        .ok_or("usage feed omitted entries")?
        .iter()
        .filter_map(|entry| entry.get("record"))
        .filter(|record| record["call_id"] == call_id)
        .cloned()
        .collect())
}

/// Wait for the one routed record of an ended call and check it.
async fn ended_record<S: MediaSubject>(s: &S, call_id: &str) -> Result<UsageRecord, String> {
    let records = tokio::time::timeout(STATUS_POLL_TIMEOUT, async {
        loop {
            let records = call_records(s, call_id).await?;
            if !records.is_empty() {
                break Ok::<_, String>(records);
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .map_err(|_| "no ended call usage record")??;
    require(records.len() == 1, "expected one openai_live usage record")?;
    let record: UsageRecord = serde_json::from_value(records[0].clone()).map_err(err)?;
    check_usage_record(&record).map_err(err)?;
    require(
        record.status == UsageStatus::Ended && record.principal == "alice",
        "wrong ended usage attribution",
    )?;
    Ok(record)
}

/// A decimal quantity in nanounits, so "1.5" and "1.500" compare equal.
fn nanos(quantity: &str) -> Option<u128> {
    let (whole, fraction) = quantity.split_once('.').unwrap_or((quantity, ""));
    if fraction.len() > 9 {
        return None;
    }
    let whole: u128 = whole.parse().ok()?;
    let fraction: u128 = if fraction.is_empty() {
        0
    } else {
        format!("{fraction:0<9}").parse().ok()?
    };
    Some(whole * 1_000_000_000 + fraction)
}

async fn camera_time<S: MediaSubject>(
    s: &S,
    call_id: &str,
    expected_ms: u64,
) -> Result<(), String> {
    let record = ended_record(s, call_id).await?;
    let video: Vec<_> = record
        .measurements
        .iter()
        .filter(|m| m.role.as_str() == "input_video")
        .collect();
    require(video.len() == 1, "expected one input_video measurement")?;
    let measurement = video[0];
    require(
        measurement.unit.as_str() == "second"
            && measurement.measure == Measure::Billed
            && measurement.source == Source::CallerReported,
        "camera time is not billed caller_reported seconds",
    )?;
    require(
        nanos(&measurement.quantity) == Some(u128::from(expected_ms) * 1_000_000),
        "camera time is not the smaller of video_ms and the attached duration",
    )?;
    require(
        !record.incomplete,
        "record with reported camera time is incomplete",
    )
}

async fn drain_watch<S: MediaSubject>(s: &S, call_id: &str) -> Result<Vec<WatchEvent>, String> {
    s.poll_watch("alice", call_id)
        .await
        .map_err(err)?
        .into_iter()
        .map(|event| {
            let event: WatchEvent = serde_json::from_value(event).map_err(err)?;
            check_watch_event(&event).map_err(err)?;
            require(event.call_id == call_id, "watch returned the wrong call_id")?;
            Ok(event)
        })
        .collect()
}

async fn wait_ended<S: MediaSubject>(s: &S, call_id: &str) -> Result<Vec<WatchEvent>, String> {
    tokio::time::timeout(STATUS_POLL_TIMEOUT, async {
        let mut events = Vec::new();
        loop {
            events.extend(drain_watch(s, call_id).await?);
            if events.iter().any(|e| e.event_type.as_str() == "ended") {
                return Ok(events);
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .map_err(|_| "watch did not push ended".to_string())?
}

pub(super) async fn run<S: MediaSubject>(
    s: &S,
    routing: &RecordingRoutingPeer,
    vendor: &RecordingVendor,
    model: &str,
    name: &str,
) -> Result<(), String> {
    s.configure_voice_front("agent", None).await.map_err(err)?;
    match name {
        "openai_live_offer_before_admission" => {
            offer_before_admission(s, routing, vendor, model).await
        }
        "openai_live_offer_repeat" => offer_repeat(s, vendor, model).await,
        "openai_live_offer_change_ends_call" => offer_change(s, vendor, model).await,
        "openai_live_no_call_started" => no_call_started(s, vendor, model).await,
        "openai_live_video_other_protocol" => video_other_protocol(s, vendor).await,
        "openai_live_video_recorded" => video_recorded(s, vendor, model).await,
        "openai_live_video_missing_incomplete" => video_missing(s, vendor, model).await,
        "openai_live_relay_unknown_call" => relay_unknown_call(s, vendor, model).await,
        "openai_live_no_say" => no_say(s, vendor, model).await,
        _ => Err("unrecognized openai_live case".into()),
    }
}

async fn offer_before_admission<S: MediaSubject>(
    s: &S,
    routing: &RecordingRoutingPeer,
    vendor: &RecordingVendor,
    model: &str,
) -> Result<(), String> {
    let routing_before = routing.calls().len();
    let usage_before = feed(s).await?;
    let oversize = format!("v=0\r\n{}", "a".repeat(65_537 - 5));
    let malformed = offer("1").replacen("v=0\r\n", "", 1);
    for bad in [
        None,
        Some(""),
        Some(malformed.as_str()),
        Some(oversize.as_str()),
    ] {
        let body = refusal(
            s,
            "alice",
            TOKEN,
            token_request(CALL, model, bad),
            "invalid_params",
            Some("offer_sdp"),
        )
        .await?;
        require(
            body["detail"]["class"] == "permanent",
            "offer refusal is not permanent",
        )?;
    }
    require(
        routing.calls().len() == routing_before
            && feed(s).await? == usage_before
            && vendor.live_sessions().is_empty(),
        "offer refusal admitted, wrote usage or created a vendor session",
    )?;
    // The refusals did not consume the call_id.
    live_token(s, vendor, model, CALL, &offer("1")).await?;
    Ok(())
}

async fn offer_repeat<S: MediaSubject>(
    s: &S,
    vendor: &RecordingVendor,
    model: &str,
) -> Result<(), String> {
    let first = live_token(s, vendor, model, CALL, &offer("1")).await?;
    let retry = live_token(s, vendor, model, CALL, &offer("1")).await?;
    require(
        retry == first,
        "equal offer repeat changed the recorded answer",
    )?;
    s.advance_clock(400).await.map_err(err)?;
    let later = live_token(s, vendor, model, CALL, &offer("1")).await?;
    require(
        later == first,
        "equal offer repeat changed the recorded answer",
    )?;
    require(
        vendor.live_sessions().len() == 1,
        "equal offer repeat created another vendor session",
    )
}

async fn offer_change<S: MediaSubject>(
    s: &S,
    vendor: &RecordingVendor,
    model: &str,
) -> Result<(), String> {
    live_token(s, vendor, model, CALL, &offer("1")).await?;
    s.open_watch("alice", CALL).await.map_err(err)?;
    refusal(
        s,
        "alice",
        TOKEN,
        token_request(CALL, model, Some(&offer("2"))),
        "call_id_reuse",
        None,
    )
    .await?;
    tokio::time::timeout(STATUS_POLL_TIMEOUT, async {
        while !vendor.live_sessions().iter().all(|session| session.closed) {
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .map_err(|_| "a different offer did not end the vendor session")?;
    require(
        vendor.live_sessions().len() == 1,
        "a different offer created another vendor session",
    )?;
    wait_ended(s, CALL).await?;
    ended_record(s, CALL).await?;
    refusal(
        s,
        "alice",
        TOKEN,
        token_request(CALL, model, Some(&offer("1"))),
        "call_id_reuse",
        None,
    )
    .await?;
    Ok(())
}

async fn no_call_started<S: MediaSubject>(
    s: &S,
    vendor: &RecordingVendor,
    model: &str,
) -> Result<(), String> {
    let first = live_token(s, vendor, model, CALL, &offer("1")).await?;
    refusal(
        s,
        "alice",
        "realtime.call_started",
        json!({"call_id":CALL,"token_ref":"kit-openai-live-reference",
            "vendor_session_id":first.vendor_session_id}),
        "token_call_mismatch",
        None,
    )
    .await?;
    require(
        live_token(s, vendor, model, CALL, &offer("1")).await? == first
            && vendor.live_sessions().iter().all(|session| !session.closed),
        "refused call_started changed the call",
    )
}

async fn video_other_protocol<S: MediaSubject>(
    s: &S,
    vendor: &RecordingVendor,
) -> Result<(), String> {
    let request = json!({"call_id":OTHER_CALL,"agent_id":"agent","purpose":"dictation",
        "model":OTHER_MODEL,"decision_id":"decision"});
    let token = call(s, "alice", TOKEN, request).await?;
    let token_ref = token["token_ref"]
        .as_str()
        .ok_or("openai_realtime token omitted token_ref")?;
    vendor.open_session(
        "openai-live-other-session",
        token_ref,
        json!([{"role":"input_audio","unit":"second","quantity":"1","measure":"billed","source":"vendor_reply"}]),
    );
    call(
        s,
        "alice",
        "realtime.call_started",
        json!({"call_id":OTHER_CALL,"token_ref":token_ref,"vendor_session_id":"openai-live-other-session"}),
    )
    .await?;
    refusal(
        s,
        "alice",
        END,
        json!({"call_id":OTHER_CALL,"video_ms":1_000}),
        "invalid_params",
        Some("video_ms"),
    )
    .await?;
    require(
        call_records(s, OTHER_CALL).await?.is_empty(),
        "refused call_ended ended the call",
    )?;
    end(s, OTHER_CALL, None).await?;
    ended_record(s, OTHER_CALL).await?;
    Ok(())
}

async fn video_recorded<S: MediaSubject>(
    s: &S,
    vendor: &RecordingVendor,
    model: &str,
) -> Result<(), String> {
    // The caller reports more camera time than the call lasted, then less.
    for (call_id, tag, video_ms, expected_ms) in
        [(CALL, "1", 60_000, 2_000), (SECOND_CALL, "2", 1_250, 1_250)]
    {
        live_token(s, vendor, model, call_id, &offer(tag)).await?;
        s.advance_clock(2_000).await.map_err(err)?;
        end(s, call_id, Some(video_ms)).await?;
        camera_time(s, call_id, expected_ms).await?;
    }
    Ok(())
}

async fn video_missing<S: MediaSubject>(
    s: &S,
    vendor: &RecordingVendor,
    model: &str,
) -> Result<(), String> {
    live_token(s, vendor, model, CALL, &offer("1")).await?;
    s.advance_clock(1_000).await.map_err(err)?;
    end(s, CALL, None).await?;
    let record = ended_record(s, CALL).await?;
    require(
        record
            .measurements
            .iter()
            .all(|m| m.role.as_str() != "input_video"),
        "call ended without video_ms has an input_video measurement",
    )?;
    require(
        record.incomplete,
        "call ended without video_ms is not incomplete",
    )
}

async fn relay_unknown_call<S: MediaSubject>(
    s: &S,
    vendor: &RecordingVendor,
    model: &str,
) -> Result<(), String> {
    live_token(s, vendor, model, CALL, &offer("1")).await?;
    refusal(
        s,
        "alice",
        "realtime.tool_call",
        json!({"call_id":CALL,"tool_call_id":"tool-1","name":"ask",
            "arguments":{"question":"What time is it?"},"elapsed_ms":0}),
        "unknown_call",
        None,
    )
    .await?;
    refusal(
        s,
        "alice",
        "realtime.call_report",
        json!({"call_id":CALL,"seq":1,"usage":[],"transcript":[],"said":[]}),
        "unknown_call",
        None,
    )
    .await?;
    Ok(())
}

async fn no_say<S: MediaSubject>(
    s: &S,
    vendor: &RecordingVendor,
    model: &str,
) -> Result<(), String> {
    live_token(s, vendor, model, CALL, &offer("1")).await?;
    s.open_watch("alice", CALL).await.map_err(err)?;
    s.push_voice_front_reply("alice", CALL, "Here is the answer.")
        .await
        .map_err(err)?;
    end(s, CALL, Some(0)).await?;
    let mut events = wait_ended(s, CALL).await?;
    events.extend(drain_watch(s, CALL).await?);
    require(
        events.iter().all(|e| e.event_type.as_str() != "say"),
        "openai_live watch pushed say",
    )
}
