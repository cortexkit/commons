use super::*;
use cortexkit_role_media::errors::{offer_sdp_invalid, protocol_unsupported, purpose_unsupported};
use cortexkit_role_media::realtime::{CallEndedRequest, CallProtocol, TokenAnswer, TokenRequest};

mod gemini;

#[derive(Default)]
pub(super) struct Extras {
    pub vendor: RecordingVendor,
    pub speech_check: bool,
    pub packs: BTreeMap<(String, String), Value>,
    pub front_unavailable: BTreeMap<String, String>,
    /// Streams reach this provider as `reserved:<caller>`.
    pub reserved_stream_callers: bool,
    pub openai_live_model: Option<String>,
    pub openai_live_companion_model: Option<&'static str>,
    vendor_calls: BTreeMap<(String, String), VendorCall>,
    streams: BTreeMap<(String, String), Stream>,
    seen: BTreeSet<(String, String)>,
    waiting: BTreeMap<(String, String), Vec<HeldAudio>>,
    refuse_stream: bool,
    tokens: BTreeMap<String, Token>,
    calls: BTreeMap<(String, String), Call>,
    ended: BTreeSet<(String, String)>,
    watches: BTreeMap<(String, String), Vec<Value>>,
}
/// The vendor's id of a live call, with the members of the request that created it,
/// which every repeat must name again.
#[derive(Clone)]
struct VendorCall {
    id: String,
    model: Value,
    agent_id: Value,
    decision_id: Value,
    /// The one admission of a `gemini_live` call. An `openai_live` call keeps it in
    /// `calls`, where the fixture renews it by itself.
    lease: Option<Lease>,
}
struct HeldAudio {
    frame: Value,
    expires: tokio::time::Instant,
    reply: tokio::sync::oneshot::Sender<SubjectResult<Value>>,
}

impl Fake {
    pub(super) async fn stream_audio_call(&self, p: &str, frame: Value) -> SubjectResult<Value> {
        let receiver = {
            let mut st = self.state.lock().unwrap();
            let id = frame["stream_id"].as_str().unwrap_or("").to_string();
            let key = (p.to_string(), id.clone());
            let known = st.extra.seen.contains(&key);
            let ended_grace = known && st.fault("stream_audio_ended_no_grace");
            if (known && !ended_grace)
                || st.fault("stream_audio_before_open")
                || st.fault("stream_audio_open_grace")
                || (st.fault("stream_audio_principal_scope")
                    && st.extra.streams.keys().any(|(_, sid)| sid == &id))
            {
                return st.call(p, "media.stream_audio", frame);
            }
            st.prune_waiting_audio();
            if !st.extra.waiting.contains_key(&key)
                && st
                    .extra
                    .waiting
                    .keys()
                    .filter(|(owner, _)| owner == p)
                    .count()
                    >= 4
            {
                return Err(refuse("stream_closed", None));
            }
            let waiting = st.extra.waiting.entry(key).or_default();
            if waiting.len() >= 8 {
                return Err(refuse("stream_seq_mismatch", None));
            }
            let (reply, receiver) = tokio::sync::oneshot::channel();
            waiting.push(HeldAudio {
                frame,
                expires: tokio::time::Instant::now() + std::time::Duration::from_millis(2000),
                reply,
            });
            receiver
        };
        match tokio::time::timeout(std::time::Duration::from_millis(2000), receiver).await {
            Ok(Ok(answer)) => answer,
            _ => {
                self.state.lock().unwrap().prune_waiting_audio();
                Err(refuse("stream_closed", None))
            }
        }
    }
}

struct Stream {
    lease: Lease,
    first: Value,
    script: Script,
    steps: VecDeque<ScriptStep>,
    seq: u64,
    pending: BTreeMap<u64, Value>,
    audio: Vec<Vec<u8>>,
    bytes: u64,
    active: bool,
    admission: String,
    events: Vec<Value>,
    segments: Vec<Value>,
    closed: bool,
    answer: Option<Value>,
}
#[derive(Clone)]
struct Token {
    lease: Lease,
    principal: String,
    request: Value,
    expiry: u64,
    admission: String,
    interaction: Option<String>,
    pass: String,
}
#[derive(Clone)]
struct Lease {
    key: String,
    admission: String,
    pin: Value,
    account: Value,
    renewal: u64,
    /// When the fixture renews next. On `gemini_live`, which it doesn't renew, when
    /// the call lapses.
    next: u64,
}
struct Call {
    token: Token,
    request: Value,
    answer: Value,
    ended: bool,
    /// Why the provider ended the call; none while it runs or if the caller did.
    failure: Option<Value>,
    silence: u64,
    gemini: gemini::GeminiCall,
    live: Option<LiveCall>,
}
/// An `openai_live` call: the fixture created its vendor session at token time.
struct LiveCall {
    session: String,
    offer_hash: String,
    attached_at: u64,
    video_ms: Option<u64>,
}

impl Call {
    /// Something from the token answer that nothing else may quote.
    fn secret(&self) -> String {
        if self.live.is_some() {
            return self.answer["answer_sdp"].as_str().unwrap_or("").into();
        }
        self.token.pass.clone()
    }
}

/// Milliseconds as a decimal count of seconds, without trailing zeros.
fn seconds(ms: u64) -> String {
    let (whole, fraction) = (ms / 1000, ms % 1000);
    if fraction == 0 {
        whole.to_string()
    } else {
        format!("{whole}.{fraction:03}")
            .trim_end_matches('0')
            .to_string()
    }
}

impl State {
    fn prune_waiting_audio(&mut self) {
        let now = tokio::time::Instant::now();
        self.extra.waiting.retain(|_, frames| {
            frames.retain(|held| !held.reply.is_closed() && held.expires > now);
            !frames.is_empty()
        });
    }

    pub(super) fn release_waiting_audio(&mut self, p: &str, id: &str, accepted: bool) {
        if let Some(mut frames) = self.extra.waiting.remove(&(p.into(), id.into())) {
            frames.sort_by_key(|held| held.frame["seq"].as_u64().unwrap_or(0));
            for held in frames {
                let answer = if accepted && held.expires > tokio::time::Instant::now() {
                    self.call(p, "media.stream_audio", held.frame)
                } else {
                    Err(refuse("stream_closed", None))
                };
                let _ = held.reply.send(answer);
            }
        }
    }
    pub(super) fn extra_times(&self) -> Vec<u64> {
        self.extra
            .streams
            .values()
            .filter(|s| !s.closed)
            .map(|s| s.lease.next)
            .chain(
                self.extra
                    .calls
                    .values()
                    .filter(|c| !c.ended)
                    .flat_map(|c| {
                        [c.token.lease.next, c.silence]
                            .into_iter()
                            .chain(c.gemini.deadlines())
                    }),
            )
            .chain(
                self.extra
                    .vendor_calls
                    .iter()
                    .filter(|(key, _)| !self.extra.calls.contains_key(key))
                    .filter_map(|(_, call)| Some(call.lease.as_ref()?.next)),
            )
            .collect()
    }
    fn renew_extra(&mut self, lease: &mut Lease, req: &Value) -> SubjectResult<bool> {
        if lease.pin["lease_valid_until_ms"].as_u64().unwrap() <= self.now() {
            return Ok(false);
        }
        lease.renewal += 1;
        let mut params = json!({"provider":"fixture","model":req["model"],"conversation_key":lease.key,"admission_id":format!("{}/renew/{}",lease.admission,lease.renewal),"mode":"renew","expected_pin":{"id":lease.pin["id"],"generation":lease.pin["generation"]},"hold_wait_max_s":0});
        if self.fault("stream_realtime_admission_lifecycle") {
            params["hold_wait_max_s"] = json!(1);
        }
        match self.routing.call("route.account_for", params) {
            Ok(v) => {
                lease.pin = v["pin"].clone();
                lease.next = self.now()
                    + ((lease.pin["lease_valid_until_ms"].as_u64().unwrap() - self.now()) * 3 / 4)
                        .max(1);
            }
            Err(_) => {
                lease.next =
                    (self.now() + 100).min(lease.pin["lease_valid_until_ms"].as_u64().unwrap());
            }
        }
        Ok(true)
    }
    pub(super) fn extra_close(&mut self, p: &str, id: &str) -> SubjectResult<()> {
        let key = (p.into(), id.into());
        if let Some(mut st) = self.extra.streams.remove(&key) {
            if !st.closed {
                if st.active {
                    self.extra_record(p, ("stream_id", id), &st.first, "cancelled", None, None);
                }
                self.extra_observe(&st.admission, "run_finished")?;
                st.closed = true;
                st.active = false;
            }
            self.extra.streams.insert(key, st);
        }
        Ok(())
    }
    pub(super) fn extra_release(&mut self, model: &str) -> SubjectResult<()> {
        if model != "stream" {
            return Ok(());
        }
        let streams = std::mem::take(&mut self.extra.streams);
        for (key, mut st) in streams {
            if !st.closed && !st.active && st.bytes > 0 {
                st.active = true;
                self.extra_observe(&st.admission, "admission_started")?;
                // The held stream now starts its scripted attempt, without consuming another frame.
                if matches!(st.steps.front(), Some(ScriptStep::Pause)) {
                    st.steps.pop_front();
                }
            }
            self.extra.streams.insert(key, st);
        }
        Ok(())
    }
    pub(super) fn extra_call(
        &mut self,
        p: &str,
        method: &str,
        params: Value,
    ) -> SubjectResult<Value> {
        match method {
            "context.for_agent" => {
                if !self.allowed(p, &params["agent_id"]) && !self.fault("context_pack_admission") {
                    return Err(refuse("unknown_agent", None));
                }
                let pack = self
                    .extra
                    .packs
                    .get(&(
                        params["agent_id"].as_str().unwrap_or("").into(),
                        params["purpose"].as_str().unwrap_or("").into(),
                    ))
                    .cloned()
                    .unwrap_or(Value::Null);
                if params["if_version"] == pack["version"]
                    && params.get("if_version").is_some()
                    && !self.fault("context_pack_if_version")
                {
                    Ok(json!({"unchanged":true,"version":pack["version"]}))
                } else {
                    Ok(pack)
                }
            }
            "realtime.token" => self.mint(p, params),
            "realtime.call_started" => self.attach_call(p, params),
            "realtime.call_report" => self.gemini_report(p, params),
            "realtime.call_ended" => {
                let id = params["call_id"].as_str().unwrap();
                let key = (p.into(), id.into());
                if params.get("final").is_some() {
                    let request: CallEndedRequest = serde_json::from_value(params.clone())
                        .map_err(|_| refuse("invalid_params", Some("final")))?;
                    self.gemini_final(&key, request)?;
                }
                if params.get("video_ms").is_some() {
                    self.live_video(&key, params.clone())?;
                }
                if self.fault("call_usage_repeat_writes_record") {
                    self.duplicate_call_usage(&key);
                }
                self.end_unattached(&key)?;
                self.end_call_key(&key)?;
                if self.fault("calls_scoped_by_principal") {
                    let keys: Vec<_> = self
                        .extra
                        .calls
                        .keys()
                        .filter(|(_, i)| i == id)
                        .cloned()
                        .collect();
                    for key in keys {
                        self.end_call_key(&key)?;
                    }
                }
                if self.fault("call_ended_unrecorded") {
                    self.extra_observe("unrecorded", "run_finished")?;
                }
                let once = self.fault("restart_failure_answered_once");
                let failure = self.extra.calls.get_mut(&key).and_then(|call| {
                    if once {
                        call.failure.take()
                    } else {
                        call.failure.clone()
                    }
                });
                self.extra.ended.insert(key);
                let mut answer = json!({"call_id":id,"status":"ended"});
                if let Some(failure) = failure {
                    answer["failure"] = failure;
                }
                Ok(answer)
            }
            _ => Err(SubjectError::new("unknown extra method")),
        }
    }
    /// Keep `video_ms` for an `openai_live` call; refuse it on a `gemini_live` one.
    fn live_video(&mut self, key: &(String, String), params: Value) -> SubjectResult<()> {
        let request: CallEndedRequest = serde_json::from_value(params)
            .map_err(|_| refuse("invalid_params", Some("video_ms")))?;
        request
            .validate()
            .map_err(|e| refuse(&e.code, e.field.as_deref()))?;
        let accept_other = self.fault("call_ended_refuses_other_protocol_members");
        if let Some(call) = self.extra.calls.get_mut(key).filter(|c| !c.ended) {
            match call.live.as_mut() {
                Some(live) => live.video_ms = request.video_ms,
                None if !accept_other => return Err(refuse("invalid_params", Some("video_ms"))),
                None => {}
            }
        }
        Ok(())
    }
    fn allowed(&self, p: &str, agent: &Value) -> bool {
        self.principals.as_ref().is_some_and(|ps| {
            ps.agents.iter().any(|a| {
                agent.as_str() == Some(a.agent_id.as_str())
                    && (a.owner == p || a.context_readers.iter().any(|r| r == p))
            })
        })
    }
    fn extra_admit(
        &mut self,
        p: &str,
        id: &str,
        req: &Value,
        stream: bool,
    ) -> SubjectResult<Lease> {
        // Nobody bills an engine on this computer, so routing is never asked.
        if stream && self.local_stream() {
            return Ok(Lease {
                key: String::new(),
                admission: String::new(),
                pin: Value::Null,
                account: Value::Null,
                renewal: 0,
                next: u64::MAX,
            });
        }
        let p = if stream && self.extra.reserved_stream_callers {
            &format!("reserved:{p}")
        } else {
            p
        };
        let key = if stream {
            format!(
                "stream:{}",
                sha256(
                    serde_json::to_string(&json!({"principal":p,"stream_id":id}))
                        .unwrap()
                        .as_bytes()
                )
            )
        } else {
            format!(
                "call:{}",
                sha256(
                    serde_json::to_string(&json!({"call_id":id,"principal":p}))
                        .unwrap()
                        .as_bytes()
                )
            )
        };
        let unique = self.id("").parse::<u64>().unwrap();
        let admission = format!("{key}/{}/{unique:032x}", if stream { "s" } else { "t" });
        let answer = self.routing.call("route.account_for",json!({"provider":"fixture","model":req["model"],"decision_id":req["decision_id"],"conversation_key":key,"admission_id":admission,"hold_wait_max_s":0})).map_err(|e| self.routing_refusal(e))?;
        let pin = answer["pin"].clone();
        let next = self.now()
            + ((pin["admission_valid_until_ms"].as_u64().unwrap() - self.now()) * 3 / 4).max(1);
        Ok(Lease {
            key,
            admission,
            pin,
            account: answer["account"].clone(),
            renewal: 0,
            next,
        })
    }
    fn local_stream(&self) -> bool {
        self.engines
            .iter()
            .any(|e| e.kind == Kind::StreamTranscribe && e.local)
    }
    fn extra_observe(&self, admission: &str, kind: &str) -> SubjectResult<()> {
        if admission.is_empty() {
            return Ok(());
        }
        self.routing.call("route.account_observe",json!({"kind":kind,"admission_id":admission,"event_id":format!("{admission}/{}",if kind == "run_finished" {"finished"} else {"started"})}))?;
        Ok(())
    }
    fn extra_record(
        &mut self,
        p: &str,
        (work, id): (&str, &str),
        req: &Value,
        status: &str,
        failure: Option<Value>,
        usage: Option<Value>,
    ) {
        let record_id = if work == "call_id" {
            let identity = if self.fault("call_usage_record_principal") {
                json!([id, "fixture", req["model"]])
            } else {
                json!([p, id, "fixture", req["model"]])
            };
            format!(
                "call-record:{}",
                sha256(serde_json::to_string(&identity).unwrap().as_bytes())
            )
        } else {
            self.id("record")
        };
        let mut v = json!({"record_id":record_id,"principal":p,"provider":"fixture","model":req["model"],"decision_id":req["decision_id"],"charge_basis":"vendor","credential_ref":"fixture-credential","auth_method":"api_key","started_at_ms":self.now(),"finished_at_ms":self.now(),"status":status,"selectors":{},"measurements":usage.unwrap_or(json!([]))});
        v[work] = json!(id);
        if work == "call_id" && self.fault("call_usage_loses_decision") {
            v.as_object_mut().unwrap().remove("decision_id");
        }
        if let Some(agent_id) = req["agent_id"].as_str() {
            v["caller"] = json!({"agent_id":agent_id,"device":null});
        }
        if let Some(f) = failure {
            v["failure"] = f;
        }
        self.usage
            .push(json!({"seq":self.usage.len()+1,"record":v}));
    }
    fn check_token_rule(&self, req: &Value) -> SubjectResult<()> {
        if self.fault("privacy_ignored") {
            return Ok(());
        }
        let kind = if self.fault("privacy_token_as_stream") {
            Kind::StreamTranscribe
        } else {
            Kind::Realtime
        };
        self.check_media_rule(kind, &req["model"])
    }
    fn mint(&mut self, p: &str, mut req: Value) -> SubjectResult<Value> {
        if self.fault("privacy_before_unknown_agent") {
            self.check_token_rule(&req)?;
        }
        if self.fault("realtime_front_check_order") {
            self.front_ready(&req)?;
        }
        if !self.allowed(p, &req["agent_id"])
            && !self.fault("realtime_token_refuses_unadmitted_principal")
        {
            return Err(refuse("unknown_agent", None));
        }
        let id = req["call_id"].as_str().unwrap_or("").to_string();
        let key = (p.into(), id.clone());
        let is_live = self.extra.openai_live_model.as_deref() == req["model"].as_str()
            && self.extra.openai_live_model.is_some();
        if self.extra.ended.contains(&key) && !self.fault("ended_call_never_reattaches") {
            return Err(refuse("call_id_reuse", None));
        }
        if !self.fault("call_id_bounds") && !(1..=128).contains(&id.chars().count()) {
            return Err(refuse("invalid_params", Some("call_id")));
        }
        if req.get("decision_id").is_none() && !self.fault("realtime_token_requires_decision") {
            return Err(refuse("invalid_params", Some("decision_id")));
        }
        if req["decision_id"]
            .as_str()
            .is_some_and(|id| id.chars().count() > 256)
            && !self.fault("gemini_live_repeat_decision_unbounded")
        {
            return Err(refuse("invalid_params", Some("decision_id")));
        }
        let repeats = self.extra.vendor_calls.contains_key(&key);
        if repeats
            && req["purpose"] != "voice_front"
            && self.fault("live_call_repeat_other_purpose_is_reuse")
        {
            return Err(refuse("call_id_reuse", None));
        }
        if req["purpose"] != "voice_front" && !self.fault("realtime_token_refuses_unknown_purpose")
        {
            if self.fault("unknown_purpose_admitted") {
                self.extra_admit(p, &id, &req, false)?;
            }
            return Err(if self.fault("unknown_purpose_invalid_params") {
                refuse("invalid_params", Some("purpose"))
            } else {
                SubjectError::refused(json!(purpose_unsupported()))
            });
        }
        if !self.fault("realtime_token_requires_realtime_engine")
            && !self
                .engines
                .iter()
                .any(|e| e.kind.as_str() == "realtime" && req["model"] == e.model)
        {
            return Err(refuse("unsupported", Some("model")));
        }
        self.check_same_call(&key, &req)?;
        let mut request: TokenRequest = serde_json::from_value(req.clone())
            .map_err(|_| refuse("invalid_params", Some("params")))?;
        if let Some(languages) = &request.languages {
            if request.validate().is_err() && !self.fault("languages_unchecked") {
                return Err(refuse("invalid_params", Some("languages")));
            }
            if languages.iter().any(|tag| tag == "qaa") && self.fault("unknown_language_refused") {
                return Err(refuse("invalid_params", Some("languages")));
            }
            if repeats && self.fault("repeat_other_languages_is_reuse") {
                return Err(refuse("call_id_reuse", None));
            }
        }
        if self.fault("empty_protocols_invalid")
            && request.protocols.as_ref().is_some_and(Vec::is_empty)
        {
            return Err(refuse("invalid_params", Some("protocols")));
        }
        let protocol = if is_live {
            CallProtocol::OpenAiLive
        } else {
            CallProtocol::GeminiLive
        };
        if request.protocols.is_none() && self.fault("absent_protocols_offer_all") {
            request.protocols = Some(vec![protocol.clone()]);
        }
        if !request.offers_protocol(&protocol)
            && !(repeats && self.fault("live_call_repeat_protocols_unchecked"))
        {
            if self.fault("protocol_refusal_admitted") {
                self.extra_admit(p, &id, &req, false)?;
            }
            return Err(explained(json!(protocol_unsupported(
                &protocol,
                &request.model
            ))));
        }
        if is_live && request.check_offer_sdp().is_err() {
            if self.fault("openai_live_offer_before_admission") {
                self.extra_admit(p, &id, &req, false)?;
            }
            return Err(SubjectError::refused(json!(offer_sdp_invalid())));
        }
        if is_live {
            if let Some(answer) = self.recorded_live_answer(&key, &req)? {
                return Ok(answer);
            }
        }
        if self.fault("privacy_refuses_after_admission") {
            self.extra_admit(p, &id, &req, false)?;
        }
        self.check_token_rule(&req)?;
        if !self.fault("realtime_front_unavailable") {
            self.front_ready(&req)?;
        }
        let renewable = self
            .extra
            .vendor_calls
            .get(&key)
            .and_then(|call| call.lease.clone())
            .filter(|_| !self.fault("gemini_live_repeat_admitted_again"));
        let lease = match renewable {
            Some(lease) => self.renew_by_repeat(&key, lease, &req)?,
            None => {
                let mut lease = self.extra_admit(p, &id, &req, false)?;
                if !is_live {
                    lease.next = lease.pin["admission_valid_until_ms"].as_u64().unwrap();
                }
                lease
            }
        };
        if self.fault("realtime_token_uses_requested_model") {
            req["model"] = json!("another-model");
        }
        let admission = lease.admission.clone();
        let mut expiry = self.now()
            + if self.fault("realtime_token_within_max_ttl") {
                501
            } else {
                500
            };
        if !self.fault("realtime_token_within_max_ttl") {
            expiry = expiry.min(lease.pin["admission_valid_until_ms"].as_u64().unwrap());
        }
        if self.fault("realtime_token_admission_bound") {
            expiry = self.now() + 500;
        }
        if is_live {
            return self.create_live_call(p, key, req, lease, expiry);
        }
        let reference = self.id("synthetic-ref-");
        let token = self.id("synthetic-token-");
        let recorded = self.extra.vendor_calls.get(&key).cloned();
        let interaction = match recorded {
            Some(_) if self.fault("gemini_live_token_repeat") => {
                self.id("fixture-reattached-interaction-")
            }
            Some(interaction) => {
                self.extra.vendor_calls.get_mut(&key).unwrap().lease = Some(lease.clone());
                interaction.id
            }
            None => {
                let id = self.id("fixture-interaction-");
                self.record_vendor_call(&key, &id, &req, Some(lease.clone()));
                id
            }
        };
        if let Some(call) = self.extra.calls.get_mut(&key) {
            call.token.lease = lease.clone();
        }
        if self.fault("gemini_live_repeat_revokes_earlier_tokens") {
            self.extra
                .tokens
                .retain(|_, token| token.principal != p || token.request["call_id"] != id.as_str());
        }
        self.extra.tokens.insert(
            reference.clone(),
            Token {
                lease,
                principal: p.into(),
                request: req.clone(),
                expiry,
                admission,
                interaction: Some(interaction.clone()),
                pass: token.clone(),
            },
        );
        let mut answer = json!({"token":token,"token_ref":reference,"expires_at_ms":expiry,
            "model":req["model"],"provider":"fixture","protocol":"gemini_live",
            "interaction_id":interaction,
            "connect_url":format!("https://example.invalid/connect?pass={token}")});
        if self.fault("answer_without_protocol") {
            answer.as_object_mut().unwrap().remove("protocol");
        }
        Ok(answer)
    }
    /// Renew the admission of a `gemini_live` call for the caller's repeat. If it
    /// isn't granted for the call's own account, the repeat fails and the call keeps
    /// the permission it had.
    fn renew_by_repeat(
        &mut self,
        key: &(String, String),
        mut lease: Lease,
        req: &Value,
    ) -> SubjectResult<Lease> {
        if self.fault("gemini_live_repeat_does_not_renew") {
            return Ok(lease);
        }
        lease.renewal += 1;
        let number = if self.fault("gemini_live_renewal_reuses_id") {
            1
        } else {
            lease.renewal
        };
        let mut params = json!({"provider":"fixture","model":req["model"],"conversation_key":lease.key,"admission_id":format!("{}/renew/{number}",lease.admission),"mode":"renew","expected_pin":{"id":lease.pin["id"],"generation":lease.pin["generation"]},"hold_wait_max_s":0});
        if self.fault("gemini_live_renewal_carries_decision") {
            params["decision_id"] = req["decision_id"].clone();
        }
        if self.fault("gemini_live_repeat_renews_twice") {
            let answer = self.routing.call("route.account_for", params)?;
            lease.pin = answer["pin"].clone();
            lease.renewal += 1;
            params = json!({"provider":"fixture","model":req["model"],"conversation_key":lease.key,"admission_id":format!("{}/renew/{}",lease.admission,lease.renewal),"mode":"renew","expected_pin":{"id":lease.pin["id"],"generation":lease.pin["generation"]},"hold_wait_max_s":0});
        }
        let granted = self
            .routing
            .call("route.account_for", params)
            .map_err(|e| self.routing_refusal(e))
            .and_then(|answer| {
                let same = |member| answer["account"][member] == lease.account[member];
                if (same("account_id") || self.fault("gemini_live_other_account_accepted"))
                    && (same("credential_id")
                        || self.fault("gemini_live_other_credential_accepted"))
                {
                    Ok(answer["pin"].clone())
                } else {
                    Err(refuse("routing_refused", None))
                }
            });
        // A refused renewal used its number, so the next one takes another.
        self.extra.vendor_calls.get_mut(key).unwrap().lease = Some(lease.clone());
        match granted {
            Ok(pin) => {
                if !self.fault("gemini_live_renewal_not_applied") {
                    lease.next = pin["admission_valid_until_ms"].as_u64().unwrap();
                }
                if lease.renewal == 1 || !self.fault("gemini_live_renewal_keeps_first_pin") {
                    lease.pin = pin;
                }
                Ok(lease)
            }
            Err(_) if self.fault("gemini_live_ungranted_renewal_answered") => Ok(lease),
            Err(mut error) => {
                if self.fault("gemini_live_refused_renewal_hides_code") {
                    error = refuse("routing_refused", None);
                }
                if self.fault("gemini_live_ungranted_renewal_admits_again") {
                    return self.extra_admit(&key.0, &key.1, req, false);
                }
                if self.fault("gemini_live_ungranted_renewal_ends_call") {
                    self.end_call_key(key)?;
                    self.extra.ended.insert(key.clone());
                }
                if self.fault("gemini_live_ungranted_renewal_extends_call") {
                    lease.next = self.now() + 1_000;
                    self.extra.vendor_calls.get_mut(key).unwrap().lease = Some(lease.clone());
                    if let Some(call) = self.extra.calls.get_mut(key) {
                        call.token.lease = lease;
                    }
                }
                Err(error)
            }
        }
    }
    /// The caller ends a call that was never attached. The fixture leaves its
    /// admission to lapse; a provider may as well release it at once.
    fn end_unattached(&mut self, key: &(String, String)) -> SubjectResult<()> {
        if self.extra.calls.contains_key(key) {
            return Ok(());
        }
        let Some(call) = self.extra.vendor_calls.get(key).cloned() else {
            return Ok(());
        };
        let Some(lease) = call.lease else {
            return Ok(());
        };
        let first = !self.extra.ended.contains(key);
        if first && self.fault("unattached_end_releases_at_once")
            || self.fault("unattached_end_releases_every_time")
        {
            self.extra_observe(&lease.admission, "run_finished")?;
        }
        if first && self.fault("unattached_end_writes_record") {
            self.record_unattached(key, &call.model);
        }
        Ok(())
    }
    fn record_unattached(&mut self, key: &(String, String), model: &Value) {
        let request = json!({"model":model,"decision_id":"decision","agent_id":"agent"});
        self.extra_record(&key.0, ("call_id", &key.1), &request, "ended", None, None);
    }
    /// End the `gemini_live` calls whose admission lapsed before `call_started`.
    fn lapse_unattached(&mut self) {
        let lapsed: Vec<_> = self
            .extra
            .vendor_calls
            .iter()
            .filter(|(key, call)| {
                !self.extra.calls.contains_key(key)
                    && !self.extra.ended.contains(key)
                    && call
                        .lease
                        .as_ref()
                        .is_some_and(|lease| lease.next <= self.now())
            })
            .filter_map(|(key, call)| {
                let admission = call.lease.as_ref()?.admission.clone();
                Some((key.clone(), call.model.clone(), admission))
            })
            .collect();
        for (key, model, admission) in lapsed {
            if self.fault("gemini_live_lapsed_call_admitted_again") {
                self.extra.vendor_calls.get_mut(&key).unwrap().lease = None;
                continue;
            }
            let releases = usize::from(self.fault("unattached_lapse_releases_once"))
                + 2 * usize::from(self.fault("unattached_lapse_releases_twice"));
            for _ in 0..releases {
                // What routing answers changes nothing for a call that is over.
                let _ = self.extra_observe(&admission, "run_finished");
            }
            if self.fault("gemini_live_unattached_lapse_recorded") {
                self.record_unattached(&key, &model);
            }
            self.extra.ended.insert(key);
        }
    }
    fn record_vendor_call(
        &mut self,
        key: &(String, String),
        id: &str,
        req: &Value,
        lease: Option<Lease>,
    ) {
        self.extra.vendor_calls.insert(
            key.clone(),
            VendorCall {
                id: id.into(),
                model: req["model"].clone(),
                agent_id: req["agent_id"].clone(),
                decision_id: req["decision_id"].clone(),
                lease,
            },
        );
    }
    /// The recorded answer of an `openai_live` call for an equal offer. Another
    /// offer ends the call.
    fn recorded_live_answer(
        &mut self,
        key: &(String, String),
        req: &Value,
    ) -> SubjectResult<Option<Value>> {
        if self.extra.ended.contains(key) {
            return Ok(None);
        }
        let Some((offer_hash, answer)) = self.extra.calls.get(key).and_then(|call| {
            let live = call.live.as_ref()?;
            Some((live.offer_hash.clone(), call.answer.clone()))
        }) else {
            return Ok(None);
        };
        let offer = req["offer_sdp"].as_str().unwrap_or("");
        if offer_hash != sha256(offer.as_bytes()) {
            if !self.fault("openai_live_offer_change_ends_call") {
                self.end_call_key(key)?;
            }
            return Err(refuse("call_id_reuse", None));
        }
        // With this fault the caller goes on and creates a second vendor session.
        if self.fault("openai_live_offer_repeat") {
            return Ok(None);
        }
        if !self.fault("privacy_live_repeat_unchecked") {
            self.check_token_rule(req)?;
        }
        Ok(Some(answer))
    }
    /// Refuse a repeat that names another model or agent than the recorded call. The
    /// purpose needs no comparison: the member check has already refused every
    /// purpose but `voice_front`.
    fn check_same_call(&mut self, key: &(String, String), req: &Value) -> SubjectResult<()> {
        let Some(recorded) = self.extra.vendor_calls.get(key).cloned() else {
            return Ok(());
        };
        if req["decision_id"] != recorded.decision_id
            && self.fault("live_call_repeat_other_decision_refused")
        {
            return Err(refuse("call_id_reuse", None));
        }
        let other_model =
            req["model"] != recorded.model && !self.fault("live_call_repeat_other_model_answered");
        let other_agent = req["agent_id"] != recorded.agent_id
            && !self.fault("live_call_repeat_other_agent_answered");
        if !other_model && !other_agent {
            return Ok(());
        }
        if other_model && self.fault("live_call_repeat_other_model_ends_call") {
            self.end_call_key(key)?;
            self.extra.ended.insert(key.clone());
        }
        if other_agent && self.fault("live_call_repeat_other_agent_changes_call") {
            if let Some(call) = self.extra.calls.get_mut(key) {
                call.token.request["agent_id"] = req["agent_id"].clone();
            }
        }
        Err(refuse("call_id_reuse", None))
    }
    /// Create the vendor session from the offer and attach the call at once, as
    /// an `openai_live` provider does before it answers.
    fn create_live_call(
        &mut self,
        p: &str,
        key: (String, String),
        req: Value,
        lease: Lease,
        expiry: u64,
    ) -> SubjectResult<Value> {
        let offer = req["offer_sdp"].as_str().unwrap_or("").to_string();
        let (session, answer_sdp) = self.extra.vendor.create_live_session(&offer)?;
        self.record_vendor_call(&key, &session, &req, None);
        let mut answer = serde_json::to_value(TokenAnswer::openai_live(
            expiry,
            "fixture".into(),
            req["model"].as_str().unwrap_or("").into(),
            answer_sdp,
            session.clone(),
        ))
        .map_err(|e| SubjectError::new(e.to_string()))?;
        if self.fault("answer_without_protocol") {
            answer.as_object_mut().unwrap().remove("protocol");
        }
        let admission = lease.admission.clone();
        self.extra_observe(&admission, "admission_started")?;
        let call = Call {
            token: Token {
                lease,
                principal: p.into(),
                request: req,
                expiry,
                admission,
                interaction: None,
                pass: String::new(),
            },
            request: json!({"call_id":key.1,"vendor_session_id":session}),
            answer: answer.clone(),
            ended: false,
            failure: None,
            // The vendor carries the media, so the fixture never ends a live call for silence.
            silence: u64::MAX,
            gemini: gemini::GeminiCall::default(),
            live: Some(LiveCall {
                session,
                offer_hash: sha256(offer.as_bytes()),
                attached_at: self.now(),
                video_ms: None,
            }),
        };
        self.extra.calls.insert(key, call);
        Ok(answer)
    }
    fn front_ready(&self, req: &Value) -> SubjectResult<()> {
        if let Some(reason) = req["agent_id"]
            .as_str()
            .and_then(|id| self.extra.front_unavailable.get(id))
        {
            let mut error = refuse("front_unavailable", None);
            error.refusal.as_mut().unwrap()["detail"]["reason"] = json!(reason);
            return Err(error);
        }
        Ok(())
    }
    pub(super) fn watch_open(&mut self, p: &str, id: &str) -> SubjectResult<()> {
        let key = (p.into(), id.into());
        if !self.extra.calls.contains_key(&key) {
            if self.fault("realtime_watch_scope") {
                return Ok(());
            }
            return Err(refuse("unknown_call", None));
        }
        self.extra.watches.entry(key).or_default();
        Ok(())
    }
    pub(super) fn watch_poll(&mut self, p: &str, id: &str) -> SubjectResult<Vec<Value>> {
        let key = (p.into(), id.into());
        let call = self
            .extra
            .calls
            .get(&key)
            .ok_or_else(|| refuse("unknown_call", None))?;
        let session = call.request["vendor_session_id"].as_str().unwrap();
        let pending = self.extra.vendor.take_tool_calls(session);
        let now = self.now();
        let wrong_id = self.fault("realtime_watch");
        let invalid_tool = self.fault("realtime_watch_tool_not_string");
        let quoted = self
            .fault("realtime_watch_quotes_secret")
            .then(|| call.secret());
        let events = self
            .extra
            .watches
            .get_mut(&key)
            .ok_or_else(|| refuse("unknown_call", None))?;
        for _ in 0..pending {
            events.push(json!({"type":"tool_call","call_id":id,"at_ms":now}));
        }
        let mut events = std::mem::take(events);
        for event in &mut events {
            if wrong_id {
                event["call_id"] = json!("wrong");
            }
            if invalid_tool && event["type"] == "tool_call" {
                event["tool"] = json!(true);
            }
            if let Some(quoted) = &quoted {
                event["note"] = json!(quoted);
            }
        }
        Ok(events)
    }
    fn attach_call(&mut self, p: &str, req: Value) -> SubjectResult<Value> {
        let id = req["call_id"].as_str().unwrap_or("").to_string();
        let key = (p.into(), id.clone());
        if self.extra.calls.get(&key).is_some_and(|c| c.live.is_some())
            && !self.fault("openai_live_no_call_started")
        {
            return Err(refuse("token_call_mismatch", None));
        }
        if let Some(c) = self.extra.calls.get(&key) {
            if c.request == req && !self.fault("call_started_replay_after_expiry") {
                return Ok(c.answer.clone());
            }
            if !self.fault("ended_call_never_reattaches") {
                return Err(refuse("call_id_reuse", None));
            }
        }
        if self.extra.ended.contains(&key) && !self.fault("ended_call_never_reattaches") {
            return Err(refuse("call_id_reuse", None));
        }
        let mut t = self
            .extra
            .tokens
            .get(req["token_ref"].as_str().unwrap_or(""))
            .cloned()
            .ok_or_else(|| refuse("token_call_mismatch", None))?;
        if (t.principal != p && !self.fault("call_started_refuses_other_principal"))
            || (t.request["call_id"] != id && !self.fault("realtime_token_bound_to_call"))
            || t.expiry < self.now()
        {
            return Err(refuse("token_call_mismatch", None));
        }
        let session = req["vendor_session_id"].as_str().unwrap_or("");
        if t.interaction.as_deref() != Some(session)
            && !self.fault("call_started_refuses_swapped_vendor_call")
        {
            return Err(refuse("vendor_call_mismatch", None));
        }
        self.extra_observe(&t.admission, "admission_started")?;
        // The call may have been renewed since this token was given.
        if let Some(lease) = self
            .extra
            .vendor_calls
            .get(&key)
            .and_then(|call| call.lease.clone())
        {
            t.lease = lease;
        }
        if self.fault("gemini_live_renewed_at_call_started") {
            self.renew_extra(&mut t.lease, &t.request)?;
        }
        if self.fault("gemini_live_renewed_by_provider") {
            t.lease.next = self.now() + (t.lease.next - self.now()) * 3 / 4;
        }
        let answer = json!({"call_id":id,"vendor_session_id":session});
        self.extra.calls.insert(
            key,
            Call {
                token: t,
                request: req,
                answer: answer.clone(),
                ended: false,
                failure: None,
                silence: self.now() + 3000,
                gemini: gemini::GeminiCall::default(),
                live: None,
            },
        );
        Ok(answer)
    }
    fn duplicate_call_usage(&mut self, key: &(String, String)) {
        let record = self.usage.iter().find_map(|entry| {
            let record = &entry["record"];
            (record["principal"] == key.0 && record["call_id"] == key.1).then(|| record.clone())
        });
        if let Some(record) = record {
            self.usage
                .push(json!({"seq":self.usage.len()+1,"record":record}));
        }
    }
    fn end_call_key(&mut self, key: &(String, String)) -> SubjectResult<()> {
        if let Some(mut c) = self.extra.calls.remove(key) {
            if !c.ended {
                let billed = c
                    .live
                    .as_ref()
                    .and_then(|live| self.extra.vendor.live_usage(&live.session))
                    .unwrap_or(json!([]));
                let models = billed.get("models").and_then(Value::as_array);
                let companion_model = self.extra.openai_live_companion_model;
                if c.live.is_some() && companion_model.is_none() {
                    let seconds_only = billed.as_array().is_some_and(|measurements| {
                        measurements
                            .iter()
                            .all(|m| m["role"] != "input_audio" || m["unit"] == "second")
                    });
                    if !seconds_only {
                        return Err(SubjectError::new(
                            "the vendor bills the routed model alone in seconds",
                        ));
                    }
                }
                let mut usage = models.map_or_else(
                    || billed.clone(),
                    |models| {
                        models
                            .iter()
                            .find(|model| {
                                model["provider"] == "fixture"
                                    && model["model"] == c.token.request["model"]
                            })
                            .map_or(json!([]), |model| model["measurements"].clone())
                    },
                );
                if c.token.interaction.is_some() {
                    usage = c.gemini.measurements();
                }
                if let Some(live) = &c.live {
                    if let Some(video_ms) = live.video_ms {
                        let attached = self.now().saturating_sub(live.attached_at);
                        let ms = if self.fault("openai_live_video_recorded") {
                            video_ms
                        } else {
                            video_ms.min(attached)
                        };
                        usage.as_array_mut().unwrap().push(json!({"role":"input_video","unit":"second","quantity":seconds(ms),"measure":"billed","source":"caller_reported"}));
                    }
                    if !self.fault("lapse_keeps_vendor_session") {
                        self.extra.vendor.close_live_session(&live.session)?;
                    }
                }
                if self.fault("call_end_writes_one_record") {
                    usage[0]["quantity"] = json!("2");
                }
                if self.fault("call_usage_seconds_as_tokens") {
                    usage[0]["unit"] = json!("token");
                }
                let mut request = c.token.request.clone();
                if self.fault("call_usage_wrong_model") {
                    request["model"] = json!("other-model");
                }
                self.extra_record(
                    &key.0,
                    ("call_id", &key.1),
                    &request,
                    "ended",
                    None,
                    Some(usage),
                );
                if c.token.interaction.is_some() && c.gemini.incomplete() {
                    self.usage.last_mut().unwrap()["record"]["incomplete"] = json!(true);
                }
                if c.live.as_ref().is_some_and(|live| live.video_ms.is_none())
                    && !self.fault("openai_live_video_missing_incomplete")
                {
                    self.usage.last_mut().unwrap()["record"]["incomplete"] = json!(true);
                }
                if self.fault("call_usage_extra_model") {
                    request["model"] = json!("extra-model");
                    let usage = self.usage.last().unwrap()["record"]["measurements"].clone();
                    self.extra_record(
                        &key.0,
                        ("call_id", &key.1),
                        &request,
                        "ended",
                        None,
                        Some(usage),
                    );
                }
                if models.is_none() && self.fault("call_usage_duplicate_model") {
                    self.duplicate_call_usage(key);
                }
                for model in models.into_iter().flatten() {
                    if !companion_model.is_some_and(|name| model["model"] == name) {
                        continue;
                    }
                    let billed = model["measurements"].as_array().unwrap().iter().any(|m| {
                        m["measure"] == "billed"
                            && m["quantity"]
                                .as_str()
                                .unwrap()
                                .bytes()
                                .any(|b| matches!(b, b'1'..=b'9'))
                    });
                    if !billed || self.fault("call_usage_per_billed_model") {
                        continue;
                    }
                    let mut request = c.token.request.clone();
                    request["model"] = if self.fault("call_usage_duplicate_model") {
                        c.token.request["model"].clone()
                    } else {
                        model["model"].clone()
                    };
                    self.extra_record(
                        &key.0,
                        ("call_id", &key.1),
                        &request,
                        "ended",
                        None,
                        Some(model["measurements"].clone()),
                    );
                }
                if !self.fault("ended_call_not_released") {
                    self.extra_observe(&c.token.admission, "run_finished")?;
                }
                c.ended = true;
                c.gemini.finish_tools(self.now(), true);
                let now = self.now();
                let misplaced_tool = self.fault("realtime_watch_tool_outside_call");
                if let Some(events) = self.extra.watches.get_mut(key) {
                    let mut event = json!({"type":"ended","call_id":key.1,"at_ms":now});
                    if let Some(failure) = &c.failure {
                        event["failure"] = failure.clone();
                    }
                    if misplaced_tool {
                        event["tool"] = json!("ask");
                    }
                    events.push(event);
                }
                self.extra.ended.insert(key.clone());
            }
            self.extra.calls.insert(key.clone(), c);
        }
        Ok(())
    }
    pub(super) fn extra_advance(&mut self) -> SubjectResult<()> {
        let streams = std::mem::take(&mut self.extra.streams);
        for (key, mut st) in streams {
            if !st.closed
                && st.lease.next <= self.now()
                && !self.renew_extra(&mut st.lease, &st.first)?
            {
                let mut f = failed("routing_refused", "transient");
                f["detail"] = json!({"routing_code":"account_hold"});
                if self.fault("stream_realtime_renewal_lapse") {
                    f["code"] = json!("wrong");
                }
                self.finish_stream(&key.0, &key.1, &mut st, Some(f))?;
            }
            self.extra.streams.insert(key, st);
        }
        self.lapse_unattached();
        let calls = std::mem::take(&mut self.extra.calls);
        let mut ended = Vec::new();
        for (key, mut c) in calls {
            c.gemini.finish_tools(self.now(), false);
            if !c.ended {
                let due = c.token.lease.next <= self.now();
                let provider_renews = c.live.is_some() && !self.fault("live_call_not_renewed")
                    || self.fault("gemini_live_renewed_by_provider");
                let lapsed = due
                    && !(provider_renews
                        && self.renew_extra(&mut c.token.lease, &c.token.request)?);
                if lapsed || c.silence <= self.now() {
                    ended.push(key.clone());
                }
            }
            self.extra.calls.insert(key, c);
        }
        for key in ended {
            self.end_call_key(&key)?;
        }
        Ok(())
    }
    pub(super) fn extra_restart(&mut self) -> SubjectResult<()> {
        let keys: Vec<_> = self.extra.calls.keys().cloned().collect();
        for k in keys {
            if self.fault("call_usage_restart_writes_record") && self.extra.calls[&k].ended {
                self.duplicate_call_usage(&k);
            }
            let ran = !self.extra.calls[&k].ended;
            if ran && !self.fault("restart_end_without_failure")
                || self.fault("caller_end_becomes_restart_failure")
            {
                self.extra.calls.get_mut(&k).unwrap().failure = Some(failed(
                    if self.fault("restart_failure_other_code") {
                        "engine_crashed"
                    } else {
                        "module_restarted"
                    },
                    "transient",
                ));
            }
            self.end_call_key(&k)?;
        }
        let streams = std::mem::take(&mut self.extra.streams);
        for (key, mut st) in streams {
            if !st.closed {
                if st.active && !self.fault("stream_restart") {
                    self.extra_record(
                        &key.0,
                        ("stream_id", &key.1),
                        &st.first,
                        "failed",
                        Some(failed("module_restarted", "transient")),
                        None,
                    );
                }
                self.extra_observe(&st.admission, "run_finished")?;
                st.closed = true;
                st.active = false;
                st.answer = None;
            }
            self.extra.streams.insert(key, st);
        }
        Ok(())
    }
    pub(super) fn open_stream(&mut self, p: &str, req: Value) -> SubjectResult<()> {
        let id = req["stream_id"].as_str().unwrap_or("").to_string();
        let key = (p.into(), id.clone());
        if self.extra.seen.contains(&key) && !self.fault("stream_id_reuse_refused") {
            return Err(refuse("stream_id_reuse", None));
        }
        if !self.fault("stream_id_bounds") && !(1..=128).contains(&id.chars().count()) {
            return Err(refuse("invalid_params", Some("stream_id")));
        }
        if req.get("decision_id").is_none() && !self.fault("stream_remote_requires_decision") {
            return Err(refuse("invalid_params", Some("decision_id")));
        }
        if self.extra.refuse_stream {
            self.extra.refuse_stream = false;
            if self.fault("stream_first_frame_refused") {
                self.extra.seen.insert(key);
            }
            let mut e = refuse("realtime_lane_full", None);
            e.refusal.as_mut().unwrap()["detail"]["class"] = json!("transient");
            return Err(e);
        }
        if self.fault("privacy_refuses_after_admission") {
            self.extra_admit(p, &id, &req, true)?;
        }
        if !self.fault("privacy_ignored") {
            self.check_media_rule(Kind::StreamTranscribe, &req["model"])?;
        }
        let lease = self.extra_admit(p, &id, &req, true)?;
        let admission = lease.admission.clone();
        let sc = self.scripts.get("stream").cloned().unwrap_or_default();
        self.extra.seen.insert(key.clone());
        self.extra.streams.insert(
            key,
            Stream {
                lease,
                first: req,
                steps: sc.steps.clone().into(),
                script: sc,
                seq: 0,
                pending: BTreeMap::new(),
                audio: vec![],
                bytes: 0,
                active: false,
                admission,
                events: vec![],
                segments: vec![],
                closed: false,
                answer: None,
            },
        );
        Ok(())
    }
    pub(super) fn refuse_stream(&mut self, code: &str) -> SubjectResult<()> {
        if code != "realtime_lane_full" {
            return Err(SubjectError::new(
                "refuse_next_stream accepts only realtime_lane_full",
            ));
        }
        self.extra.refuse_stream = true;
        Ok(())
    }
    pub(super) fn stream_poll(&mut self, p: &str, id: &str) -> SubjectResult<StreamObservation> {
        let bare = self.fault("stream_reply_envelope");
        let extra_keys = self.fault("stream_reply_envelope_extra_keys");
        let st = self
            .extra
            .streams
            .get_mut(&(p.into(), id.into()))
            .ok_or_else(|| SubjectError::new("unknown stream"))?;
        let mut out = StreamObservation::new()
            .with_events(std::mem::take(&mut st.events))
            .with_closed(st.closed);
        out.answer = st.answer.clone().map(|answer| {
            if bare {
                answer
            } else if extra_keys {
                json!({"result":answer,"extra":true})
            } else {
                json!({"result":answer})
            }
        });
        Ok(out)
    }
    pub(super) fn stream_frame(&mut self, p: &str, id: &str, frame: Value) -> SubjectResult<()> {
        let mut key = (p.into(), id.into());
        if self.fault("stream_audio_principal_scope") {
            if let Some(found) = self.extra.streams.keys().find(|(_, sid)| sid == id) {
                key = found.clone();
            }
        }
        let mut st = self
            .extra
            .streams
            .remove(&key)
            .ok_or_else(|| refuse("stream_closed", None))?;
        let result = self.accept_stream_frame(p, id, &mut st, frame);
        self.extra.streams.insert(key, st);
        result
    }
    pub(super) fn stream_audio_inputs(&self, p: &str, id: &str) -> SubjectResult<Vec<Vec<u8>>> {
        self.extra
            .streams
            .get(&(p.into(), id.into()))
            .map(|st| st.audio.clone())
            .ok_or_else(|| refuse("stream_closed", None))
    }
    fn accept_stream_frame(
        &mut self,
        p: &str,
        id: &str,
        st: &mut Stream,
        frame: Value,
    ) -> SubjectResult<()> {
        if st.closed {
            return Err(refuse("stream_closed", None));
        }
        let seq = frame["seq"].as_u64().unwrap();
        let arrival_order = self.fault("stream_audio_reorders_window");
        if !arrival_order
            && (seq < st.seq
                || st.pending.contains_key(&seq)
                || (seq.saturating_sub(st.seq) >= 8 && !self.fault("stream_audio_outside_window")))
        {
            return Err(refuse("stream_seq_mismatch", None));
        }
        let bytes = if frame["end"] == true {
            0
        } else {
            let decoded = frame["data"]
                .as_str()
                .and_then(|data| STANDARD.decode(data).ok())
                .filter(|data| data.len() <= 2_097_152);
            let Some(decoded) = decoded else {
                if self.fault("stream_audio_invalid_data") {
                    st.seq += 1;
                }
                if self.fault("stream_audio_invalid_data_closes_stream") {
                    st.closed = true;
                }
                return Err(refuse("invalid_params", Some("data")));
            };
            decoded.len() as u64
        };
        st.bytes += bytes;
        let e = self.engines.iter().find(|e| e.model == "stream").unwrap();
        let limit = if st.bytes > e.max_input_bytes.unwrap_or(u64::MAX) {
            Some("max_input_bytes")
        } else if st.bytes > e.max_duration_ms.unwrap_or(u64::MAX).saturating_mul(32) {
            Some("max_duration_ms")
        } else {
            None
        };
        if let Some(limit) = limit {
            let mut f = failed("input_too_large", "permanent");
            f["detail"] = json!({"field":"audio","limit":limit});
            if self.fault("stream_input_limits") {
                f["code"] = json!("wrong");
            }
            self.finish_stream(p, id, st, Some(f))?;
            if self.fault("stream_audio_crossing_frame") {
                return Ok(());
            }
            let mut e = refuse("input_too_large", Some("audio"));
            e.refusal.as_mut().unwrap()["detail"]["limit"] = json!(limit);
            return Err(e);
        }
        if arrival_order {
            return self.process_stream(p, id, st, frame);
        }
        st.pending.insert(seq, frame);
        while let Some(frame) = st.pending.remove(&st.seq) {
            st.seq += 1;
            self.process_stream(p, id, st, frame)?;
            if st.closed {
                break;
            }
        }
        Ok(())
    }
    fn process_stream(
        &mut self,
        p: &str,
        id: &str,
        st: &mut Stream,
        frame: Value,
    ) -> SubjectResult<()> {
        let audio = frame["data"].as_str().map(|d| STANDARD.decode(d).unwrap());
        let bytes = audio.as_ref().map_or(0, |v| v.len());
        if !st.active && !self.held.contains("stream") && bytes > 0 {
            st.active = true;
            self.extra_observe(&st.admission, "admission_started")?;
        }
        if st.active {
            if let Some(audio) = audio {
                st.audio.push(audio);
            }
            while let Some(step) = st.steps.pop_front() {
                match step {
                    ScriptStep::Pause => break,
                    ScriptStep::Partial(mut v) => {
                        v["type"] = json!("partial");
                        if serde_json::to_vec(&v).unwrap().len() <= 3_145_728
                            && !self.fault("stream_partials_replace_finals_append")
                        {
                            st.events.push(v);
                        }
                    }
                    ScriptStep::Final(v) => self.stream_final(st, v),
                    ScriptStep::Output(v)
                        if v["no_speech"] == true
                            && v["segments"].as_array().is_some_and(|a| !a.is_empty()) =>
                    {
                        return self.finish_stream(
                            p,
                            id,
                            st,
                            Some(failed("engine_empty_result", "transient")),
                        )
                    }
                    _ => {}
                }
            }
        }
        if frame["end"] == true {
            let silence = self.extra.speech_check && st.script.speech_check == Some(false);
            let f = if st.segments.is_empty()
                && !silence
                && !self.fault("stream_empty_result_needs_speech_check")
            {
                Some(failed("engine_empty_result", "transient"))
            } else {
                None
            };
            self.finish_stream(p, id, st, f)?;
        }
        Ok(())
    }
    fn stream_final(&self, st: &mut Stream, v: Value) {
        let oversized = serde_json::to_vec(&v).unwrap().len() > 3_145_600;
        if oversized && !self.fault("stream_oversize_final_splits") {
            let words = v["words"].as_array().unwrap();
            for chunk in words.chunks(1000) {
                let text = chunk
                    .iter()
                    .map(|w| w["text"].as_str().unwrap())
                    .collect::<Vec<_>>()
                    .join(" ");
                self.push_final(
                    st,
                    json!({"segment":st.segments.len(),"text":text,"words":chunk}),
                );
            }
        } else {
            self.push_final(st, v);
        }
    }
    fn push_final(&self, st: &mut Stream, mut v: Value) {
        if !v["text"].as_str().unwrap_or("").trim().is_empty() {
            st.segments.push(v.clone());
        }
        v["type"] = json!("final");
        st.events.push(v);
    }
    fn finish_stream(
        &mut self,
        p: &str,
        id: &str,
        st: &mut Stream,
        f: Option<Value>,
    ) -> SubjectResult<()> {
        let status = if f.is_some() { "failed" } else { "done" };
        let mut out = json!({"segments":st.segments});
        if let Some(f) = f.clone() {
            out["failure"] = f;
        } else {
            out["no_speech"] = json!(st.segments.is_empty());
        }
        if let Some(bias) = st.first.get("bias") {
            out["bias_applied"] = self.dropped_bias(bias, "stream_bias_local_without_limit");
        }
        let encoded = serde_json::to_vec(&out).unwrap();
        if encoded.len() > 3_145_728 {
            out = json!({"output_object":self.store(p,&encoded,"application/json")});
        }
        st.answer = Some(out);
        st.closed = true;
        if st.active && !self.local_stream() {
            self.extra_record(p, ("stream_id", id), &st.first, status, f, None);
        }
        self.extra_observe(&st.admission, "run_finished")?;
        Ok(())
    }
}
