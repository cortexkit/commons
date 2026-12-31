use super::*;
use crate::subject::StreamObservation;

pub const CASES: &[&str] = &[
    "stream_reply_envelope",
    "realtime_watch",
    "stream_input_limits",
    "stream_audio_reorders_window",
    "stream_audio_outside_window",
    "stream_audio_principal_scope",
    "stream_audio_crossing_frame",
    "stream_audio_invalid_data",
    "stream_audio_before_open",
    "stream_audio_open_grace",
    "stream_audio_ended_no_grace",
    "stream_id_reuse_refused",
    "stream_first_frame_refused",
    "stream_restart",
    "stream_oversize_final_splits",
    "stream_partials_replace_finals_append",
    "stream_empty_result_needs_speech_check",
    "stream_remote_requires_decision",
    "stream_id_bounds",
    "bias_trim_phrase_limit",
    "stream_bias_local_without_limit",
    "context_pack_admission",
    "context_pack_if_version",
    "realtime_token_uses_requested_model",
    "realtime_token_requires_realtime_engine",
    "realtime_token_requires_decision",
    "realtime_token_refuses_unadmitted_principal",
    "realtime_token_bound_to_call",
    "realtime_token_within_max_ttl",
    "realtime_front_unavailable",
    "realtime_front_check_order",
    "realtime_token_refuses_unknown_purpose",
    "realtime_token_takes_languages",
    "call_started_replay_after_expiry",
    "call_started_refuses_swapped_vendor_call",
    "call_started_refuses_other_principal",
    "calls_scoped_by_principal",
    "call_ended_unrecorded",
    "ended_call_never_reattaches",
    "live_call_token_repeat_other_call",
    "call_end_writes_one_record",
    "call_usage_per_billed_model",
    "call_usage_duplicate_model",
    "call_id_bounds",
    "stream_realtime_admission_lifecycle",
    "stream_realtime_renewal_lapse",
    "gemini_live_protocol_before_admission",
    "gemini_live_token_repeat",
    "gemini_live_renewal_refused",
    "gemini_live_renewal_other_account",
    "gemini_live_unattached_lapse",
    "gemini_live_tool_idempotency",
    "gemini_live_tool_deadline",
    "gemini_live_report_once",
    "gemini_live_final_reports",
    "gemini_live_ended_unchanged",
    "gemini_live_tool_name_prefix",
    "openai_live_protocol_before_admission",
    "openai_live_offer_before_admission",
    "openai_live_offer_repeat",
    "openai_live_offer_change_ends_call",
    "openai_live_no_call_started",
    "call_ended_refuses_other_protocol_members",
    "openai_live_video_recorded",
    "openai_live_video_missing_incomplete",
    "openai_live_relay_unknown_call",
    "openai_live_no_say",
];

fn first(id: &str) -> Value {
    json!({"stream_id":id,"model":"stream","decision_id":"decision","format":"audio/L16;rate=16000;channels=1"})
}
fn segment(n: u64, text: &str) -> Value {
    json!({"segment":n,"text":text,"words":[]})
}
async fn open<S: MediaSubject>(s: &S, id: &str) -> Result<(), String> {
    s.open_stream("alice", first(id)).await.map_err(err)
}
async fn audio<S: MediaSubject>(s: &S, id: &str, seq: u64, bytes: usize) -> Result<(), String> {
    send_audio(
        s,
        "alice",
        json!({"stream_id":id,"seq":seq,"data":STANDARD.encode(vec![0;bytes])}),
    )
    .await
}
async fn send_audio<S: MediaSubject>(s: &S, principal: &str, params: Value) -> Result<(), String> {
    let answer = call(
        s,
        principal,
        cortexkit_role_media::streams::STREAM_AUDIO_OP,
        params,
    )
    .await?;
    require(
        answer == json!({}),
        "stream_audio acknowledgement is not empty",
    )
}
async fn observe<S: MediaSubject>(
    s: &S,
    id: &str,
    terminal: bool,
) -> Result<StreamObservation, String> {
    let started = Instant::now();
    let mut all = Vec::new();
    loop {
        let remaining = STATUS_POLL_TIMEOUT.saturating_sub(started.elapsed());
        let mut v = tokio::time::timeout(remaining, s.poll_stream("alice", id))
            .await
            .map_err(|_| "stream poll exceeded ceiling".to_string())?
            .map_err(err)?;
        all.append(&mut v.events);
        if !terminal || v.closed {
            v.events = all;
            return Ok(v);
        }
        require(
            started.elapsed() < STATUS_POLL_TIMEOUT,
            "stream never closed",
        )?;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
async fn finish<S: MediaSubject>(s: &S, id: &str, seq: u64) -> Result<StreamObservation, String> {
    send_audio(s, "alice", json!({"stream_id":id,"seq":seq,"end":true})).await?;
    observe(s, id, true).await
}
async fn open_refused<S: MediaSubject>(
    s: &S,
    params: Value,
    code: &str,
    field: Option<&str>,
) -> Result<Value, String> {
    let e = s
        .open_stream("alice", params)
        .await
        .err()
        .ok_or("first frame accepted")?;
    let v = e.refusal.ok_or("first frame was not ERROR")?;
    require(
        v["code"] == code
            && v["detail"]["class"]
                == if matches!(code, "routing_refused" | "realtime_lane_full") {
                    "transient"
                } else {
                    "permanent"
                },
        &format!("first-frame refusal: {v}"),
    )?;
    if let Some(f) = field {
        require(v["detail"]["field"] == f, "first-frame field")?;
    }
    Ok(v)
}
pub(super) fn balanced(
    r: &RecordingRoutingPeer,
    started: usize,
    released: usize,
) -> Result<(), String> {
    let admissions = calls(r, "route.account_for")
        .into_iter()
        .filter(|v| v["mode"] != "renew")
        .collect::<Vec<_>>();
    let starts = events(r, "admission_started");
    let ends = events(r, "run_finished");
    require(
        starts.len() == started && ends.len() == released,
        &format!("observations: starts {starts:?}, finishes {ends:?}"),
    )?;
    let ids = ends
        .iter()
        .map(|v| v["admission_id"].clone())
        .collect::<Vec<_>>();
    let start_ids: Vec<_> = starts.iter().map(|v| v["admission_id"].clone()).collect();
    for (i, id) in start_ids.iter().enumerate() {
        require(
            !start_ids[..i].contains(id) && admissions.iter().any(|a| a["admission_id"] == *id),
            "started observation is duplicated or names another admission",
        )?;
        if released >= started {
            require(ids.contains(id), "started admission was not released")?;
        }
    }
    for (i, id) in ids.iter().enumerate() {
        require(
            !ids[..i].contains(id) && admissions.iter().any(|a| a["admission_id"] == *id),
            "release is duplicated or names another admission",
        )?;
    }
    Ok(())
}
async fn wait_started(r: &RecordingRoutingPeer, count: usize) -> Result<(), String> {
    let start = Instant::now();
    loop {
        if events(r, "admission_started").len() >= count {
            return Ok(());
        }
        require(
            start.elapsed() < STATUS_POLL_TIMEOUT,
            "engine never sent admission_started",
        )?;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
async fn answer<S: MediaSubject>(s: &S, observation: &StreamObservation) -> Result<Value, String> {
    let v = decode_reply(observation.answer.clone().ok_or("stream missing answer")?)?;
    if let Some(object) = v.get("output_object") {
        require(object["mime"] == "application/json", "stream output MIME")?;
        let bytes = read_all(s, object).await?;
        serde_json::from_slice(&bytes).map_err(err)
    } else {
        Ok(v)
    }
}

pub(super) async fn run<S: MediaSubject>(
    s: &S,
    r: &RecordingRoutingPeer,
    vendor: &RecordingVendor,
    name: &str,
) -> Result<(), String> {
    let mut es = engines();
    es.extend(live_calls::engines(&s.capabilities()));
    let mut e = serde_json::to_value(&es[0]).map_err(err)?;
    e["bias_limit"] = json!({"unit":"phrase","max":3});
    es[0] = serde_json::from_value(e).map_err(err)?;
    s.configure_engines(es.clone()).await.map_err(err)?;
    if name == "stream_realtime_admission_lifecycle" {
        return admission_lifecycle(s, r, vendor).await;
    }
    if name == "stream_realtime_renewal_lapse" {
        return renewal_lapse(s, r, vendor).await;
    }
    if name.starts_with("stream_") {
        return streams(s, r, name, es).await;
    }
    if name == "bias_trim_phrase_limit" {
        let bias = json!({"terms":[{"text":"one","weight":1.0},{"text":"two","weight":0.8},{"text":"three","weight":0.6},{"text":"four","weight":0.4},{"text":"five","weight":0.2}],"prompt":"never forwarded"});
        script(
            s,
            "transcribe",
            vec![ScriptStep::Output(transcript("words"))],
        )
        .await?;
        let mut req = request("biased", "transcribe");
        req["input"]["bias"] = bias.clone();
        let id = submit(s, req).await?;
        let out = result(s, &id).await?;
        let inputs = s.engine_inputs("transcribe").await.map_err(err)?;
        require(
            inputs.len() == 1
                && inputs[0]["bias"] == json!({"terms":bias["terms"].as_array().unwrap()[..3]}),
            "engine_inputs did not forward exactly three ranked terms without prompt",
        )?;
        return require(
            out["bias_applied"] == json!({"terms_used":3,"terms_dropped":2,"prompt_used":false}),
            "bias_applied is not exact",
        );
    }
    if name.starts_with("context_pack_") {
        return packs(s, name).await;
    }
    live_calls::run(s, r, vendor, name, es).await
}

async fn streams<S: MediaSubject>(
    s: &S,
    r: &RecordingRoutingPeer,
    name: &str,
    mut es: Vec<Engine>,
) -> Result<(), String> {
    match name {
        "stream_reply_envelope" => {
            script(s, "stream", vec![ScriptStep::Final(segment(0, "words"))]).await?;
            open(s, "envelope").await?;
            audio(s, "envelope", 0, 32).await?;
            let observation = finish(s, "envelope", 1).await?;
            require(
                answer(s, &observation).await?
                    == json!({"segments":[segment(0,"words")],"no_speech":false}),
                "stream answer changed",
            )
        }
        "stream_bias_local_without_limit" => {
            let e = es.iter_mut().find(|e| e.model == "stream").unwrap();
            e.local = true;
            s.configure_engines(es).await.map_err(err)?;
            script(s, "stream", vec![ScriptStep::Final(segment(0, "words"))]).await?;
            let id = "local-biased";
            let mut req = first(id);
            req["bias"] = json!({
                "terms":[{"text":"one","weight":1.0},{"text":"two","weight":0.5}],
                "prompt":"never forwarded",
            });
            s.open_stream("alice", req).await.map_err(err)?;
            audio(s, id, 0, 32).await?;
            let v = answer(s, &finish(s, id, 1).await?).await?;
            require(
                v["segments"] == json!([segment(0, "words")]) && v.get("failure").is_none(),
                "a local stream with bias did not run",
            )?;
            require(
                v["bias_applied"] == json!({"terms_used":0,"terms_dropped":2,"prompt_used":false}),
                "bias_applied doesn't report every term as dropped",
            )
        }
        "stream_audio_before_open" => {
            script(s, "stream", vec![ScriptStep::Final(segment(0, "ordered"))]).await?;
            let id = "audio-before-open";
            let delayed_open = async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                open(s, id).await
            };
            let (one, zero, opened) = tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(
                    send_audio(
                        s,
                        "alice",
                        json!({"stream_id":id,"seq":1,"data":STANDARD.encode([2;2])})
                    ),
                    send_audio(
                        s,
                        "alice",
                        json!({"stream_id":id,"seq":0,"data":STANDARD.encode([1;2])})
                    ),
                    delayed_open,
                )
            })
            .await
            .map_err(|_| "audio waiting for its open exceeded grace ceiling".to_string())?;
            opened?;
            one?;
            zero?;
            answer(s, &finish(s, id, 2).await?).await?;
            require(
                s.stream_audio_inputs("alice", id)
                    .await
                    .map_err(err)?
                    .concat()
                    == vec![1, 1, 2, 2],
                "audio held before open was not transcribed in seq order",
            )?;
            balanced(r, 1, 1)
        }
        "stream_audio_open_grace" => {
            let began = Instant::now();
            tokio::time::timeout(
                Duration::from_secs(3),
                refusal(
                    s,
                    "alice",
                    cortexkit_role_media::streams::STREAM_AUDIO_OP,
                    json!({"stream_id":"never-opened","seq":0,"data":STANDARD.encode([0;2])}),
                    "stream_closed",
                    None,
                ),
            )
            .await
            .map_err(|_| "unknown stream audio exceeded open grace ceiling".to_string())??;
            // Allow 100 ms of transport and timer measurement tolerance around 2,000 ms.
            require(
                began.elapsed() >= Duration::from_millis(1900),
                "unknown stream audio was refused before the open grace expired",
            )?;
            require(
                r.calls().is_empty() && records(s).await?.is_empty(),
                "unopened audio admitted or wrote usage",
            )
        }
        "stream_audio_ended_no_grace" => {
            script(s, "stream", vec![ScriptStep::Final(segment(0, "ended"))]).await?;
            let id = "ended-no-grace";
            open(s, id).await?;
            audio(s, id, 0, 2).await?;
            answer(s, &finish(s, id, 1).await?).await?;
            tokio::time::timeout(
                Duration::from_millis(500),
                refusal(
                    s,
                    "alice",
                    cortexkit_role_media::streams::STREAM_AUDIO_OP,
                    json!({"stream_id":id,"seq":2,"data":STANDARD.encode([0;2])}),
                    "stream_closed",
                    None,
                ),
            )
            .await
            .map_err(|_| "ended stream audio incorrectly waited for an open grace".to_string())??;
            balanced(r, 1, 1)
        }
        "stream_audio_invalid_data" => {
            let e = es.iter_mut().find(|e| e.model == "stream").unwrap();
            e.max_input_bytes = Some(64);
            e.max_duration_ms = Some(2);
            s.configure_engines(es).await.map_err(err)?;
            script(s, "stream", vec![ScriptStep::Final(segment(0, "kept"))]).await?;
            let id = "invalid-data";
            open(s, id).await?;
            for (seq, data) in [
                STANDARD.encode(vec![0; 2_097_153]),
                "!not-base64!".into(),
                "YQ".into(),
                "YQ==\n".into(),
            ]
            .into_iter()
            .enumerate()
            {
                refusal(
                    s,
                    "alice",
                    cortexkit_role_media::streams::STREAM_AUDIO_OP,
                    json!({"stream_id":id,"seq":seq,"data":data}),
                    "invalid_params",
                    Some("data"),
                )
                .await?;
                let out = observe(s, id, false).await?;
                require(
                    !out.closed && out.answer.is_none(),
                    "invalid data closed or advanced the stream",
                )?;
                require(
                    s.stream_audio_inputs("alice", id)
                        .await
                        .map_err(err)?
                        .concat()
                        == vec![0; seq * 16]
                        && records(s).await?.is_empty(),
                    "invalid data reached the engine or wrote usage",
                )?;
                audio(s, id, seq as u64, 16).await?;
            }
            let v = answer(s, &finish(s, id, 4).await?).await?;
            require(
                v["segments"] == json!([segment(0, "kept")])
                    && v["no_speech"] == false
                    && v.get("failure").is_none(),
                "valid retry did not end normally at the exact cumulative limit",
            )?;
            require(
                s.stream_audio_inputs("alice", id)
                    .await
                    .map_err(err)?
                    .concat()
                    == vec![0; 64],
                "invalid data was held or valid retry audio was lost",
            )?;
            balanced(r, 1, 1)
        }
        "stream_audio_reorders_window" => {
            script(s, "stream", vec![ScriptStep::Final(segment(0, "ordered"))]).await?;
            open(s, "reordered").await?;
            for seq in (1..8).rev() {
                send_audio(
                    s,
                    "alice",
                    json!({"stream_id":"reordered","seq":seq,
                    "data":STANDARD.encode([seq as u8;2])}),
                )
                .await?;
            }
            require(
                s.stream_audio_inputs("alice", "reordered")
                    .await
                    .map_err(err)?
                    .concat()
                    .is_empty(),
                "buffered audio reached engine before the missing seq",
            )?;
            send_audio(
                s,
                "alice",
                json!({"stream_id":"reordered","seq":0,"data":STANDARD.encode([0;2])}),
            )
            .await?;
            let out = finish(s, "reordered", 8).await?;
            answer(s, &out).await?;
            require(
                s.stream_audio_inputs("alice", "reordered")
                    .await
                    .map_err(err)?
                    .concat()
                    == (0..8).flat_map(|n| [n; 2]).collect::<Vec<_>>(),
                "engine audio was not reordered by seq within the eight-frame window",
            )
        }
        "stream_audio_outside_window" => {
            script(s, "stream", vec![ScriptStep::Final(segment(0, "ordered"))]).await?;
            open(s, "window").await?;
            let params =
                |seq| json!({"stream_id":"window","seq":seq,"data":STANDARD.encode([1;2])});
            for seq in [8, 99] {
                refusal(
                    s,
                    "alice",
                    cortexkit_role_media::streams::STREAM_AUDIO_OP,
                    params(seq),
                    "stream_seq_mismatch",
                    None,
                )
                .await?;
            }
            send_audio(s, "alice", params(7)).await?;
            for seq in [7, 8] {
                refusal(
                    s,
                    "alice",
                    cortexkit_role_media::streams::STREAM_AUDIO_OP,
                    params(seq),
                    "stream_seq_mismatch",
                    None,
                )
                .await?;
            }
            send_audio(s, "alice", params(0)).await?;
            refusal(
                s,
                "alice",
                cortexkit_role_media::streams::STREAM_AUDIO_OP,
                params(0),
                "stream_seq_mismatch",
                None,
            )
            .await?;
            for seq in 1..7 {
                send_audio(s, "alice", params(seq)).await?;
            }
            answer(s, &finish(s, "window", 8).await?).await?;
            require(
                s.stream_audio_inputs("alice", "window")
                    .await
                    .map_err(err)?
                    .concat()
                    == vec![1; 16],
                "refused seq reached engine or valid window audio was lost",
            )
        }
        "stream_audio_principal_scope" => {
            script(s, "stream", vec![ScriptStep::Final(segment(0, "owner"))]).await?;
            open(s, "private").await?;
            let params = |id| json!({"stream_id":id,"seq":0,"data":STANDARD.encode([1;2])});
            for (principal, id) in [("bob", "private"), ("alice", "unknown"), ("bob", "unknown")] {
                let v = refusal(
                    s,
                    principal,
                    cortexkit_role_media::streams::STREAM_AUDIO_OP,
                    params(id),
                    "stream_closed",
                    None,
                )
                .await?;
                require(
                    v["detail"]["class"] == "permanent",
                    "stream_closed is not permanent",
                )?;
            }
            audio(s, "private", 0, 32).await?;
            answer(s, &finish(s, "private", 1).await?).await?;
            refusal(
                s,
                "alice",
                cortexkit_role_media::streams::STREAM_AUDIO_OP,
                params("private"),
                "stream_closed",
                None,
            )
            .await?;
            open(s, "cancelled").await?;
            s.close_stream("alice", "cancelled").await.map_err(err)?;
            refusal(
                s,
                "alice",
                cortexkit_role_media::streams::STREAM_AUDIO_OP,
                params("cancelled"),
                "stream_closed",
                None,
            )
            .await?;
            balanced(r, 1, 2)
        }
        "stream_input_limits" | "stream_audio_crossing_frame" => {
            for (i, limit) in ["max_input_bytes", "max_duration_ms"]
                .into_iter()
                .enumerate()
            {
                let e = es.iter_mut().find(|e| e.model == "stream").unwrap();
                e.max_input_bytes = Some(if i == 0 { 64 } else { 4096 });
                e.max_duration_ms = Some(if i == 0 { 2000 } else { 2 });
                s.configure_engines(es.clone()).await.map_err(err)?;
                script(
                    s,
                    "stream",
                    vec![
                        ScriptStep::Final(segment(0, "kept")),
                        ScriptStep::Pause,
                        ScriptStep::Pause,
                        ScriptStep::Final(segment(1, "must not run")),
                    ],
                )
                .await?;
                let id = format!("limit-{i}");
                open(s, &id).await?;
                audio(s, &id, 0, 32).await?;
                audio(s, &id, 1, 32).await?;
                let before = observe(s, &id, false).await?;
                require(
                    !before.closed && before.answer.is_none(),
                    "exact input limit was rejected",
                )?;
                let refused = refusal(s, "alice", cortexkit_role_media::streams::STREAM_AUDIO_OP,
                    json!({"stream_id":id,"seq":2,"data":STANDARD.encode(vec![0;if i == 0 { 1 } else { 32 }])}),
                    "input_too_large", Some("audio")).await?;
                require(
                    refused["detail"]["field"] == "audio" && refused["detail"]["limit"] == limit,
                    "crossing frame refusal lost limit detail",
                )?;
                let v = answer(s, &observe(s, &id, true).await?).await?;
                require(
                    v["failure"]["code"] == "input_too_large"
                        && v["failure"]["class"] == "permanent"
                        && v["failure"]["detail"] == json!({"field":"audio","limit":limit})
                        && v.get("no_speech").is_none(),
                    "limit failure shape",
                )?;
                require(
                    v["segments"] == json!([segment(0, "kept")]),
                    "limit transcribed crossing frame or discarded prior final",
                )?;
                require(
                    s.stream_audio_inputs("alice", &id)
                        .await
                        .map_err(err)?
                        .concat()
                        == vec![0; 64],
                    "crossing frame was transcribed",
                )?;
                let rs = wait_records(s, i + 1).await?;
                require(
                    rs.len() == i + 1
                        && rs[i]["stream_id"] == id
                        && rs[i]["status"] == "failed"
                        && rs[i]["failure"] == v["failure"],
                    "stream limit record",
                )?;
            }
            balanced(r, 2, 2)
        }
        "stream_id_reuse_refused" => {
            script(s, "stream", vec![ScriptStep::Final(segment(0, "words"))]).await?;
            open(s, "reused").await?;
            audio(s, "reused", 0, 32).await?;
            finish(s, "reused", 1).await?;
            open_refused(s, first("reused"), "stream_id_reuse", None).await?;
            s.restart().await.map_err(err)?;
            open_refused(s, first("reused"), "stream_id_reuse", None).await?;
            balanced(r, 1, 1)
        }
        "stream_first_frame_refused" => {
            let invalid = s
                .refuse_next_stream("engine_crashed")
                .await
                .err()
                .ok_or("refuse_next_stream accepted an engine failure")?;
            require(
                invalid.refusal.is_none() && invalid.message.contains("refuse_next_stream"),
                "invalid injected refusal did not name hook",
            )?;
            // The adapter injects a lane refusal; the case does not assume a lane capacity.
            for (i, code) in ["routing_refused", "realtime_lane_full"]
                .into_iter()
                .enumerate()
            {
                if i == 0 {
                    r.refuse_next(json!({"code":"account_hold","detail":{"until_ms":1000}}));
                } else {
                    s.refuse_next_stream(code).await.map_err(err)?;
                }
                let id = format!("refused-{i}");
                let refused = open_refused(s, first(&id), code, None).await?;
                if i == 0 {
                    require(
                        refused["detail"]["routing_code"] == "account_hold"
                            && refused["detail"]["retry_after_ms"] == 1000,
                        "routing refusal lost code or delay",
                    )?;
                }
                require(
                    records(s).await?.len() == i,
                    "refused first frame wrote usage",
                )?;
                balanced(r, i, i)?;
                script(s, "stream", vec![ScriptStep::Final(segment(0, "accepted"))]).await?;
                open(s, &id).await?;
                audio(s, &id, 0, 32).await?;
                let v = answer(s, &finish(s, &id, 1).await?).await?;
                require(
                    v["segments"] == json!([segment(0, "accepted")]),
                    "refused stream id was remembered",
                )?;
            }
            balanced(r, 2, 2)
        }
        "stream_remote_requires_decision" | "stream_id_bounds" => {
            let mut v = first("valid");
            let field = if name == "stream_id_bounds" {
                v["stream_id"] = json!("é".repeat(129));
                "stream_id"
            } else {
                v.as_object_mut().unwrap().remove("decision_id");
                "decision_id"
            };
            open_refused(s, v, "invalid_params", Some(field)).await?;
            require(
                r.calls().is_empty() && records(s).await?.is_empty(),
                "invalid first frame admitted/wrote",
            )
        }
        "stream_restart" => {
            for started in [true, false] {
                if !started {
                    s.hold_engine("stream").await.map_err(err)?;
                }
                script(s, "stream", vec![ScriptStep::Pause]).await?;
                let id = if started { "started" } else { "queued" };
                open(s, id).await?;
                audio(s, id, 0, 32).await?;
                if started {
                    wait_started(r, 1).await?;
                }
                balanced(r, 1, usize::from(!started))?;
                s.restart().await.map_err(err)?;
                let v = observe(s, id, true).await?;
                require(
                    v.closed && v.answer.is_none(),
                    "restarted stream returned an answer",
                )?;
                let rs = records(s).await?;
                require(
                    rs.len() == 1
                        && rs[0]["stream_id"] == "started"
                        && rs[0]["status"] == "failed"
                        && rs[0]["failure"]["code"] == "module_restarted",
                    "restart usage must record only started stream",
                )?;
                open_refused(s, first(id), "stream_id_reuse", None).await?;
            }
            s.restart().await.map_err(err)?;
            balanced(r, 1, 2)
        }
        "stream_partials_replace_finals_append" => {
            let steps = vec![
                ScriptStep::Partial(json!({"segment":0,"text":"old"})),
                ScriptStep::Pause,
                ScriptStep::Partial(json!({"segment":0,"text":"new"})),
                ScriptStep::Final(segment(0, "first")),
                ScriptStep::Pause,
                ScriptStep::Partial(json!({"segment":1,"text":"draft"})),
                ScriptStep::Partial(json!({"segment":1,"text":"replacement"})),
                ScriptStep::Final(segment(1, "second")),
            ];
            script(s, "stream", steps).await?;
            open(s, "partials").await?;
            let mut seen = Vec::new();
            for seq in 0..3 {
                audio(s, "partials", seq, 32).await?;
                seen.extend(observe(s, "partials", false).await?.events);
            }
            let o = finish(s, "partials", 3).await?;
            seen.extend(o.events.clone());
            let expected = json!([
                {"type":"partial","segment":0,"text":"old"},{"type":"partial","segment":0,"text":"new"},
                {"type":"final","segment":0,"text":"first","words":[]},
                {"type":"partial","segment":1,"text":"draft"},{"type":"partial","segment":1,"text":"replacement"},
                {"type":"final","segment":1,"text":"second","words":[]}]);
            require(
                json!(seen) == expected,
                "stream events lost/reordered partial replacements or finals",
            )?;
            require(
                answer(s, &o).await?
                    == json!({"segments":[segment(0,"first"),segment(1,"second")],"no_speech":false}),
                "stream answer contains partials or wrong finals",
            )
        }
        "stream_oversize_final_splits" => oversize(s).await,
        "stream_empty_result_needs_speech_check" => empty_streams(s).await,
        _ => Err("unimplemented stream case".into()),
    }
}

async fn oversize<S: MediaSubject>(s: &S) -> Result<(), String> {
    let words: Vec<Value> = (0..3200)
        .map(|i| json!({"text":format!("{i:04}{}", "é".repeat(512)),"start_ms":i,"end_ms":i+1}))
        .collect();
    let text = words
        .iter()
        .map(|w| w["text"].as_str().unwrap())
        .collect::<Vec<_>>()
        .join(" ");
    script(
        s,
        "stream",
        vec![
            ScriptStep::Partial(json!({"segment":0,"text":text})),
            ScriptStep::Final(json!({"segment":0,"text":text,"words":words})),
        ],
    )
    .await?;
    open(s, "large").await?;
    audio(s, "large", 0, 32).await?;
    let o = finish(s, "large", 1).await?;
    require(
        o.events.len() > 1
            && o.events
                .iter()
                .all(|v| v["type"] == "final" && serde_json::to_vec(v).unwrap().len() <= 3_145_728),
        "oversize partial emitted or final not split to message budget",
    )?;
    let mut all_words = Vec::new();
    let mut texts = Vec::new();
    for (i, e) in o.events.iter().enumerate() {
        require(
            e["segment"] == i && e["words"].as_array().is_some_and(|a| !a.is_empty()),
            "split segments not consecutive/nonempty",
        )?;
        let ws = e["words"].as_array().unwrap();
        require(
            e["text"]
                == ws
                    .iter()
                    .map(|w| w["text"].as_str().unwrap())
                    .collect::<Vec<_>>()
                    .join(" "),
            "split crossed a word boundary",
        )?;
        all_words.extend(ws.clone());
        texts.push(e["text"].as_str().unwrap());
    }
    require(
        all_words == words && texts.join(" ") == text,
        "split lost/repeated text or word timing",
    )?;
    require(
        decode_reply(o.answer.clone().ok_or("stream missing answer")?)?
            .get("output_object")
            .is_some(),
        "oversize stream answer not stored as object",
    )?;
    let out = answer(s, &o).await?;
    let expected: Vec<_> = o.events.iter().map(segment_with_words).collect();
    require(
        out == json!({"segments":expected,"no_speech":false}),
        "stored stream output differs from emitted finals",
    )
}
fn segment_with_words(e: &Value) -> Value {
    json!({"segment":e["segment"],"text":e["text"],"words":e["words"]})
}
async fn empty_streams<S: MediaSubject>(s: &S) -> Result<(), String> {
    let variants = [
        vec![],
        vec![ScriptStep::Final(segment(0, ""))],
        vec![
            ScriptStep::Final(segment(0, " \t")),
            ScriptStep::Final(segment(1, "\n")),
        ],
    ];
    let mut count = 0;
    for (i, steps) in variants.into_iter().enumerate() {
        for verdict in [None, Some(true), Some(false)] {
            let mut sc = Script::new(steps.clone());
            if let Some(v) = verdict {
                sc = sc.with_speech_check(v);
            }
            s.script_engine("stream", sc).await.map_err(err)?;
            let id = format!("empty-{count}");
            open(s, &id).await?;
            // Tone, not digital silence: only the scripted speech verdict authorizes no_speech.
            send_audio(s,
                "alice",
                json!({"stream_id":id,"seq":0,"data":STANDARD.encode(&AudioFixture::Tone.wav()[44..])}),
            )
            .await?;
            let o = finish(s, &id, 1).await?;
            let v = answer(s, &o).await?;
            let silent = s.capabilities().has_speech_check && verdict == Some(false);
            require(
                v["segments"] == json!([]),
                "empty finals leaked into answer",
            )?;
            if silent {
                require(
                    v == json!({"segments":[],"no_speech":true}),
                    "verified silence not reported",
                )?;
            } else {
                require(
                    v["failure"]["code"] == "engine_empty_result" && v.get("no_speech").is_none(),
                    &format!("empty variant {i} accepted without verified silence"),
                )?;
            }
            count += 1;
            let rs = wait_records(s, count).await?;
            require(
                rs.len() == count
                    && rs[count - 1]["status"] == if silent { "done" } else { "failed" },
                "empty stream record status",
            )?;
        }
    }
    // Output scripts can report contradictory engine-level terminal metadata.
    s.script_engine(
        "stream",
        Script::new(vec![
            ScriptStep::Pause,
            ScriptStep::Output(json!({"segments":[segment(0,"words")],"no_speech":true})),
        ])
        .with_speech_check(false),
    )
    .await
    .map_err(err)?;
    open(s, "contradiction").await?;
    audio(s, "contradiction", 0, 32).await?;
    let v = answer(s, &finish(s, "contradiction", 1).await?).await?;
    require(
        v["failure"]["code"] == "engine_empty_result" && v.get("no_speech").is_none(),
        "nonempty no_speech answer accepted",
    )
}
async fn packs<S: MediaSubject>(s: &S, name: &str) -> Result<(), String> {
    for purpose in ["bias", "front"] {
        let pack = if purpose == "bias" {
            json!({"version":"bias-v1","terms":[{"text":"name","weight":1.0}],"prompt":"context","built_at_ms":123,"privacy":{}})
        } else {
            json!({"version":"front-v1","persona":"helpful","memories":[],"board":{"card":"one"},"recent":["turn"],"built_at_ms":456,"privacy":{}})
        };
        s.configure_pack("agent", purpose, pack.clone())
            .await
            .map_err(err)?;
        for principal in ["alice", "bob"] {
            let req = json!({"agent_id":"agent","purpose":purpose});
            require(
                call(s, principal, "context.for_agent", req.clone()).await? == pack,
                "owner/reader pack differs from configured content",
            )?;
            if name == "context_pack_if_version" {
                let mut same = req.clone();
                same["if_version"] = pack["version"].clone();
                require(
                    call(s, principal, "context.for_agent", same).await?
                        == json!({"unchanged":true,"version":pack["version"]}),
                    "matching if_version not unchanged",
                )?;
                let mut different = req;
                different["if_version"] = json!(if purpose == "bias" {
                    "front-v1"
                } else {
                    "bias-v1"
                });
                require(
                    call(s, principal, "context.for_agent", different).await? == pack,
                    "version comparison crossed purposes",
                )?;
            }
        }
        if name == "context_pack_admission" {
            refusal(
                s,
                "mallory",
                "context.for_agent",
                json!({"agent_id":"agent","purpose":purpose}),
                "unknown_agent",
                None,
            )
            .await?;
            refusal(
                s,
                "alice",
                "context.for_agent",
                json!({"agent_id":"missing","purpose":purpose}),
                "unknown_agent",
                None,
            )
            .await?;
        }
    }
    Ok(())
}
/// Vendor-stated usage with a quantity that rounding would change.
pub(super) fn vendor_usage() -> Value {
    json!([{"role":"input_audio","unit":"second","quantity":"1.250000001","measure":"billed","source":"vendor_reply"}])
}
async fn no_effect<S: MediaSubject>(
    s: &S,
    r: &RecordingRoutingPeer,
    before: usize,
    count: usize,
) -> Result<(), String> {
    require(
        r.calls().len() == before && feed(s).await?["entries"].as_array().unwrap().len() == count,
        "refusal observed, admitted, released or wrote usage",
    )
}

fn check_admission_trace(r: &RecordingRoutingPeer, call_models: &[String]) -> Result<(), String> {
    use std::collections::{BTreeMap, BTreeSet};
    let mut pins: BTreeMap<String, (Value, Value, String, u64)> = BTreeMap::new();
    let mut finished = BTreeSet::new();
    for (i, (method, v)) in r.calls().iter().enumerate() {
        if method == "route.account_for" {
            require(v["hold_wait_max_s"] == 0, "admission hold_wait_max_s")?;
            let key = v["conversation_key"]
                .as_str()
                .ok_or("missing conversation_key")?
                .to_string();
            require(
                v["provider"] == "fixture"
                    && if key.starts_with("stream:") {
                        v["model"] == "stream"
                    } else {
                        call_models.iter().any(|model| v["model"] == *model)
                    },
                "admission or renewal named the wrong engine",
            )?;
            let id = v["admission_id"].as_str().ok_or("missing admission_id")?;
            if v["mode"] == "renew" {
                let previous = pins.get(&key).ok_or("renewal before admission")?;
                require(
                    v["decision_id"].is_null()
                        && v["expected_pin"] == json!({"id":previous.0,"generation":previous.1})
                        && id == format!("{}/renew/{}", previous.2, previous.3 + 1)
                        && !finished.contains(&previous.2),
                    "renewal used wrong pin, id, decision or renewed released work",
                )?;
                pins.insert(
                    key.clone(),
                    (
                        json!(format!("pin:{key}")),
                        json!(i + 1),
                        previous.2.clone(),
                        previous.3 + 1,
                    ),
                );
            } else {
                require(
                    !key.starts_with("call:") || !pins.contains_key(&key),
                    "a call was admitted twice",
                )?;
                require(
                    v["decision_id"] == "decision",
                    "first admission lost decision",
                )?;
                let (prefix, len) = if key.starts_with("stream:") {
                    ("/s/", 106)
                } else {
                    ("/t/", 104)
                };
                let suffix = id
                    .strip_prefix(&format!("{key}{prefix}"))
                    .ok_or("admission key prefix")?;
                require(
                    id.len() == len
                        && suffix.len() == 32
                        && suffix
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                    "admission id shape",
                )?;
                pins.insert(
                    key.clone(),
                    (json!(format!("pin:{key}")), json!(i + 1), id.into(), 0),
                );
            }
        } else if method == "route.account_observe" {
            let id = v["admission_id"]
                .as_str()
                .ok_or("observation admission id")?;
            let event = if v["kind"] == "run_finished" {
                require(finished.insert(id.to_string()), "admission released twice")?;
                "finished"
            } else {
                "started"
            };
            require(
                v["event_id"] == format!("{id}/{event}") && !id.contains("/renew/"),
                "observe names renewal instead of original admission",
            )?;
        }
    }
    Ok(())
}
async fn admission_lifecycle<S: MediaSubject>(
    s: &S,
    r: &RecordingRoutingPeer,
    v: &RecordingVendor,
) -> Result<(), String> {
    s.hold_engine("stream").await.map_err(err)?;
    script(
        s,
        "stream",
        vec![ScriptStep::Pause, ScriptStep::Final(segment(0, "words"))],
    )
    .await?;
    open(s, "shared").await?;
    s.open_stream("bob", first("shared")).await.map_err(err)?;
    audio(s, "shared", 0, 32).await?;
    s.advance_clock(1001).await.map_err(err)?;
    let a = calls(r, "route.account_for");
    let principals = ["alice", "bob"].map(|caller| s.stream_principal(caller));
    require(
        principals[0] != principals[1],
        "the adapter gives both stream callers one principal",
    )?;
    for (index, principal) in principals.iter().enumerate() {
        let canonical = format!("{{\"principal\":\"{principal}\",\"stream_id\":\"shared\"}}");
        require(
            a[index]["conversation_key"] == format!("stream:{}", sha256(canonical.as_bytes())),
            "stream key is not scoped by principal",
        )?;
    }
    require(
        a.iter().filter(|a| a["mode"] == "renew").count() >= 2
            && events(r, "admission_started").is_empty(),
        "queued streams did not renew before starting",
    )?;
    s.release_engine("stream").await.map_err(err)?;
    wait_started(r, 1).await?;
    s.close_stream("bob", "shared").await.map_err(err)?;
    s.advance_clock(1001).await.map_err(err)?;
    require(
        calls(r, "route.account_for")
            .iter()
            .filter(|a| a["mode"] == "renew")
            .count()
            >= 3,
        "running stream did not renew",
    )?;
    finish(s, "shared", 1).await?;
    balanced(r, 1, 2)?;
    let before = r.calls().len();
    s.advance_clock(2000).await.map_err(err)?;
    require(r.calls().len() == before, "released stream kept renewing")?;
    let mut call_models = Vec::new();
    let calls = live_calls::all(s, r, v);
    if !calls.is_empty() {
        s.configure_voice_front("agent", None).await.map_err(err)?;
    }
    for live in calls {
        live_calls::admission_lifecycle(&live).await?;
        call_models.push(live.model.clone());
    }
    check_admission_trace(r, &call_models)
}
async fn renewal_lapse<S: MediaSubject>(
    s: &S,
    r: &RecordingRoutingPeer,
    v: &RecordingVendor,
) -> Result<(), String> {
    r.set_admission_ttl_ms(500);
    script(s, "stream", vec![ScriptStep::Pause]).await?;
    open(s, "running").await?;
    audio(s, "running", 0, 32).await?;
    wait_started(r, 1).await?;
    s.hold_engine("stream").await.map_err(err)?;
    open(s, "queued").await?;
    audio(s, "queued", 0, 32).await?;
    let calls = live_calls::all(s, r, v);
    if !calls.is_empty() {
        s.configure_voice_front("agent", None).await.map_err(err)?;
    }
    for live in &calls {
        live.open("alice", &live.id("lapse")).await?;
    }
    r.refuse_renewals(true);
    s.advance_clock(501).await.map_err(err)?;
    for id in ["running", "queued"] {
        let out = answer(s, &observe(s, id, true).await?).await?;
        require(
            out["failure"]["code"] == "routing_refused"
                && out["failure"]["detail"]["routing_code"] == "account_hold",
            "lapsed stream did not report routing refusal",
        )?;
    }
    if !calls.is_empty() {
        // After ending an openai_live call itself, a provider may wait this long
        // for the caller's call_ended before it writes the records.
        s.advance_clock(30_000).await.map_err(err)?;
    }
    let rs = wait_records(s, 1 + calls.len()).await?;
    require(
        rs.len() == 1 + calls.len()
            && rs
                .iter()
                .any(|r| r["stream_id"] == "running" && r["status"] == "failed")
            && calls.iter().all(|live| {
                rs.iter()
                    .any(|r| r["call_id"] == live.id("lapse").as_str() && r["status"] == "ended")
            })
            && rs.iter().all(|r| r["stream_id"] != "queued"),
        "lapse record attribution/count",
    )?;
    require(
        v.live_sessions().iter().all(|session| session.closed),
        "lapsed openai_live call kept its vendor session",
    )?;
    balanced(r, 1 + calls.len(), 2 + calls.len())?;
    let before = r.calls().len();
    s.advance_clock(2000).await.map_err(err)?;
    no_effect(s, r, before, rs.len()).await
}
