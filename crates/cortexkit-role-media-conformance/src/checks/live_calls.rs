//! Rules of `realtime.token` and its calls that hold on every call protocol.
//! Each case runs once per protocol the adapter declares a model for.

use super::{
    stream_realtime::{balanced, vendor_usage},
    *,
};
use crate::{peers::LiveSession, subject::Capabilities};
use cortexkit_role_media::{
    errors::check_failure,
    realtime::{CallEndedAnswer, TokenAnswer, WatchEvent},
};

const TOKEN: &str = "realtime.token";
const STARTED: &str = "realtime.call_started";
const END: &str = "realtime.call_ended";
/// The routing peer's own admission lifetime, restored between two protocols.
const ADMISSION_TTL_MS: u64 = 1_000;

const REQUIRES_REALTIME_ENGINE: &str = "realtime_token_requires_realtime_engine";
const DUPLICATE_MODEL: &str = "call_usage_duplicate_model";
pub(super) const REPEAT_OTHER_CALL: &str = "live_call_token_repeat_other_call";
/// A second agent that alice may use, so that a request naming it isn't refused
/// with `unknown_agent`.
const OTHER_AGENT: &str = "other-agent";

/// The cases this module runs on every declared protocol.
pub(super) const CASES: &[&str] = &[
    "realtime_watch",
    "realtime_token_uses_requested_model",
    REQUIRES_REALTIME_ENGINE,
    "realtime_token_requires_decision",
    "realtime_token_refuses_unadmitted_principal",
    "realtime_token_refuses_unknown_purpose",
    "realtime_token_takes_languages",
    "realtime_token_bound_to_call",
    "realtime_token_within_max_ttl",
    "realtime_front_unavailable",
    "realtime_front_check_order",
    "call_started_replay_after_expiry",
    "call_started_refuses_swapped_vendor_call",
    "call_started_refuses_other_principal",
    "calls_scoped_by_principal",
    "call_ended_unrecorded",
    "call_ended_refuses_other_protocol_members",
    "ended_call_never_reattaches",
    REPEAT_OTHER_CALL,
    "call_end_writes_one_record",
    "call_usage_per_billed_model",
    DUPLICATE_MODEL,
    "call_id_bounds",
];

/// Cases about `realtime.call_started` and token references, which only a
/// `gemini_live` call has.
const GEMINI_ONLY: &[&str] = &[
    "realtime_token_bound_to_call",
    "call_started_replay_after_expiry",
    "call_started_refuses_swapped_vendor_call",
    "call_started_refuses_other_principal",
];
/// Only `openai_live` has a vendor fixture that scripts per-model billing.
/// Without a companion, this case still checks for duplicate routed records.
const OPENAI_ONLY: &[&str] = &[DUPLICATE_MODEL];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Protocol {
    GeminiLive,
    OpenAiLive,
}

/// The two call protocols under one set of steps: ask for a token, attach the
/// call, end it.
pub(super) struct Live<'a, S> {
    pub(super) s: &'a S,
    pub(super) r: &'a RecordingRoutingPeer,
    pub(super) vendor: &'a RecordingVendor,
    protocol: Protocol,
    pub(super) model: String,
    companion_model: Option<String>,
}

/// Everything a refused request must leave alone.
#[derive(PartialEq)]
struct Effects {
    routing_calls: usize,
    entries: Value,
    live_sessions: Vec<LiveSession>,
}

pub(super) fn engines(capabilities: &Capabilities) -> Vec<Engine> {
    [
        &capabilities.gemini_live_model,
        &capabilities.openai_live_model,
    ]
    .into_iter()
    .flatten()
    .map(|model| gemini_live::engine(model))
    .collect()
}

/// Why a case can't run, if the adapter declares no model for its protocol.
pub(super) fn inapplicable(name: &str, capabilities: &Capabilities) -> Option<String> {
    let gemini = capabilities.gemini_live_model.is_some();
    let openai = capabilities.openai_live_model.is_some();
    if GEMINI_ONLY.contains(&name) {
        (!gemini).then(|| "gemini_live_model is not set".into())
    } else if OPENAI_ONLY.contains(&name) {
        (!openai).then(|| "openai_live_model is not set".into())
    } else {
        (!gemini && !openai)
            .then(|| "neither gemini_live_model nor openai_live_model is set".into())
    }
}

/// One entry per declared protocol.
pub(super) fn all<'a, S: MediaSubject>(
    s: &'a S,
    r: &'a RecordingRoutingPeer,
    vendor: &'a RecordingVendor,
) -> Vec<Live<'a, S>> {
    let capabilities = s.capabilities();
    [
        (Protocol::GeminiLive, capabilities.gemini_live_model, None),
        (
            Protocol::OpenAiLive,
            capabilities.openai_live_model,
            capabilities.openai_live_companion_model,
        ),
    ]
    .into_iter()
    .filter_map(|(protocol, model, companion_model)| {
        Some(Live {
            s,
            r,
            vendor,
            protocol,
            model: model?,
            companion_model,
        })
    })
    .collect()
}

impl<S: MediaSubject> Live<'_, S> {
    pub(super) fn is_gemini(&self) -> bool {
        self.protocol == Protocol::GeminiLive
    }

    fn protocol_name(&self) -> &'static str {
        match self.protocol {
            Protocol::GeminiLive => "gemini_live",
            Protocol::OpenAiLive => "openai_live",
        }
    }

    /// A call id of this protocol's own, so that two protocols in one case don't
    /// share a call.
    pub(super) fn id(&self, name: &str) -> String {
        format!("{name}-{}", self.protocol_name())
    }

    /// A request that offers both protocols and always carries an offer: a
    /// `gemini_live` provider ignores the offer.
    pub(super) fn request(&self, id: &str) -> Value {
        json!({"call_id":id,"agent_id":"agent","purpose":"voice_front","model":self.model,
            "decision_id":"decision","protocols":["gemini_live","openai_live"],
            "offer_sdp":openai_live::offer(&offer_tag(id))})
    }

    /// Request a token and check the answer against the requested protocol.
    pub(super) async fn token(&self, principal: &str, id: &str) -> Result<TokenAnswer, String> {
        let request = self.request(id);
        let body = call(self.s, principal, TOKEN, request.clone()).await?;
        self.check_answer(&request, body)
    }

    fn check_answer(&self, request: &Value, body: Value) -> Result<TokenAnswer, String> {
        let answer: TokenAnswer = serde_json::from_value(body)
            .map_err(|e| format!("malformed {} token answer: {e}", self.protocol_name()))?;
        answer.validate().map_err(err)?;
        require(
            answer.protocol.as_str() == self.protocol_name(),
            "token answer did not name the model's protocol",
        )?;
        if !self.is_gemini() {
            let offer = request["offer_sdp"].as_str().unwrap_or("");
            openai_live::created_from_offer(self.vendor, &answer, offer)?;
        }
        Ok(answer)
    }

    /// The vendor's id for the call: the interaction on `gemini_live`, the
    /// session on `openai_live`.
    fn vendor_id(&self, token: &TokenAnswer) -> Result<String, String> {
        if self.is_gemini() {
            token.interaction_id.clone()
        } else {
            token.vendor_session_id.clone()
        }
        .ok_or_else(|| "token answer omitted the vendor's id for the call".into())
    }

    fn started_request(&self, id: &str, token: &TokenAnswer) -> Result<Value, String> {
        Ok(
            json!({"call_id":id,"token_ref":token.token_ref,"vendor_session_id":self.vendor_id(token)?}),
        )
    }

    /// Attach the call. On `openai_live` the provider did that with the token.
    pub(super) async fn attach(
        &self,
        principal: &str,
        id: &str,
        token: &TokenAnswer,
    ) -> Result<(), String> {
        if !self.is_gemini() {
            return Ok(());
        }
        let answer = call(self.s, principal, STARTED, self.started_request(id, token)?).await?;
        require(
            answer == json!({"call_id":id,"vendor_session_id":self.vendor_id(token)?}),
            "attach answer",
        )
    }

    pub(super) async fn open(&self, principal: &str, id: &str) -> Result<TokenAnswer, String> {
        let token = self.token(principal, id).await?;
        self.attach(principal, id, &token).await?;
        Ok(token)
    }

    async fn ended_answer(&self, principal: &str, id: &str) -> Result<Value, String> {
        call(self.s, principal, END, json!({"call_id":id})).await
    }

    pub(super) async fn end(&self, principal: &str, id: &str) -> Result<(), String> {
        require(
            self.ended_answer(principal, id).await? == json!({"call_id":id,"status":"ended"}),
            "end answer",
        )
    }

    async fn refused(
        &self,
        principal: &str,
        request: Value,
        code: &str,
        field: Option<&str>,
    ) -> Result<Value, String> {
        refusal(self.s, principal, TOKEN, request, code, field).await
    }

    async fn effects(&self) -> Result<Effects, String> {
        Ok(Effects {
            routing_calls: self.r.calls().len(),
            entries: feed(self.s).await?["entries"].clone(),
            live_sessions: self.vendor.live_sessions(),
        })
    }

    async fn unchanged(&self, before: &Effects) -> Result<(), String> {
        require(
            self.effects().await? == *before,
            "a request without effect reached routing or the vendor, or wrote usage",
        )
    }

    /// Admissions started and released so far.
    fn observed(&self) -> (usize, usize) {
        (
            events(self.r, "admission_started").len(),
            events(self.r, "run_finished").len(),
        )
    }

    fn balanced(
        &self,
        before: (usize, usize),
        started: usize,
        released: usize,
    ) -> Result<(), String> {
        balanced(self.r, before.0 + started, before.1 + released)
    }

    /// The call's usage records, once there are at least `count`.
    async fn call_records(&self, id: &str, count: usize) -> Result<Vec<Value>, String> {
        let started = Instant::now();
        loop {
            let entries = feed(self.s).await?["entries"].clone();
            let found: Vec<_> = entries
                .as_array()
                .ok_or("missing usage entries")?
                .iter()
                .filter_map(|entry| entry.get("record"))
                .filter(|record| record["call_id"] == id)
                .cloned()
                .collect();
            if found.len() >= count {
                return Ok(found);
            }
            require(
                started.elapsed() < STATUS_POLL_TIMEOUT,
                "missing call usage records",
            )?;
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// A numeric session id for the offer's `o=` line, different for each call id.
fn offer_tag(id: &str) -> String {
    let hash = sha256(id.as_bytes());
    u32::from_str_radix(&hash[..8], 16)
        .unwrap_or_default()
        .to_string()
}

pub(super) async fn run<S: MediaSubject>(
    s: &S,
    r: &RecordingRoutingPeer,
    vendor: &RecordingVendor,
    name: &str,
    engines: Vec<Engine>,
) -> Result<(), String> {
    s.configure_voice_front("agent", None).await.map_err(err)?;
    for live in all(s, r, vendor) {
        if (GEMINI_ONLY.contains(&name) && !live.is_gemini())
            || (OPENAI_ONLY.contains(&name) && live.is_gemini())
        {
            continue;
        }
        r.set_admission_ttl_ms(ADMISSION_TTL_MS);
        run_one(&live, name, &engines)
            .await
            .map_err(|e| format!("{}: {e}", live.protocol_name()))?;
    }
    Ok(())
}

async fn run_one<S: MediaSubject>(
    live: &Live<'_, S>,
    name: &str,
    engines: &[Engine],
) -> Result<(), String> {
    match name {
        "realtime_token_uses_requested_model" => requested_model(live).await,
        REQUIRES_REALTIME_ENGINE => requires_realtime_engine(live, engines).await,
        "realtime_token_requires_decision" | "call_id_bounds" => {
            let mut request = live.request(&live.id("call"));
            let field = if name == "call_id_bounds" {
                request["call_id"] = json!("é".repeat(129));
                "call_id"
            } else {
                request.as_object_mut().unwrap().remove("decision_id");
                "decision_id"
            };
            let before = live.effects().await?;
            live.refused("alice", request, "invalid_params", Some(field))
                .await?;
            live.unchanged(&before).await
        }
        "realtime_token_refuses_unknown_purpose" => unknown_purpose(live).await,
        "realtime_token_takes_languages" => languages(live).await,
        "realtime_token_refuses_unadmitted_principal" => unadmitted_principal(live).await,
        "realtime_token_bound_to_call"
        | "call_started_refuses_swapped_vendor_call"
        | "call_started_refuses_other_principal" => wrong_attach(live, name).await,
        "realtime_token_within_max_ttl" => within_max_ttl(live).await,
        "realtime_front_unavailable" | "realtime_front_check_order" => {
            front_readiness(live, name == "realtime_front_check_order").await
        }
        "call_started_replay_after_expiry" => replay_after_expiry(live).await,
        "calls_scoped_by_principal" => scoped_by_principal(live).await,
        "call_ended_unrecorded" => ended_unrecorded(live).await,
        "ended_call_never_reattaches" | "call_end_writes_one_record" => call_ends(live).await,
        "call_usage_per_billed_model" | DUPLICATE_MODEL => call_usage(live).await,
        REPEAT_OTHER_CALL => repeat_other_call(live, engines).await,
        "call_ended_refuses_other_protocol_members" => other_protocol_members(live).await,
        "realtime_watch" => watch(live).await,
        _ => Err("unimplemented live call case".into()),
    }
}

async fn requested_model<S: MediaSubject>(live: &Live<'_, S>) -> Result<(), String> {
    let id = live.id("model");
    let token = live.open("alice", &id).await?;
    require(
        token.model == live.model && token.provider == "fixture",
        "requested model/decision not used",
    )?;
    // A repeat of a gemini_live request renews the admission, and a renewal names
    // no decision, so the last request to routing need not be the admission.
    live.token("alice", &id).await?;
    let admissions = token_admissions(live);
    require(
        admissions.len() == 1,
        "the call was not admitted once for the requested model",
    )?;
    require(
        matches!(admissions[0]["mode"].as_str(), None | Some("admit"))
            && admissions[0]["decision_id"] == "decision"
            && admissions[0]["hold_wait_max_s"] == 0,
        "requested model/decision not used",
    )?;
    live.end("alice", &id).await
}

async fn requires_realtime_engine<S: MediaSubject>(
    live: &Live<'_, S>,
    engines: &[Engine],
) -> Result<(), String> {
    let before = live.effects().await?;
    for model in ["transcribe", "stream"] {
        let mut request = live.request(&live.id(model));
        request["model"] = json!(model);
        live.refused("alice", request, "unsupported", Some("model"))
            .await?;
    }
    live.unchanged(&before).await?;
    // The same model may be declared once per kind; the token takes the realtime one.
    let mut both = engines.to_vec();
    let mut transcribe = both
        .iter()
        .find(|e| e.kind == Kind::Transcribe)
        .ok_or("fixture has no transcribe engine")?
        .clone();
    transcribe.model = live.model.clone();
    both.push(transcribe);
    live.s.configure_engines(both).await.map_err(err)?;
    let declared = call(live.s, "alice", "role.describe", json!({})).await?;
    cortexkit_role_media::describe::check_describe_value(&declared).map_err(err)?;
    let id = live.id("both-kinds");
    let token = live.open("alice", &id).await?;
    require(token.model == live.model, "token changed the model")?;
    live.end("alice", &id).await
}

async fn unknown_purpose<S: MediaSubject>(live: &Live<'_, S>) -> Result<(), String> {
    for purpose in ["dictation", "future_purpose"] {
        let id = live.id(purpose);
        let mut request = live.request(&id);
        request["purpose"] = json!(purpose);
        // The purpose is checked with the other members: after who may ask, and
        // before the voice front's readiness.
        live.s
            .configure_voice_front("agent", Some("fork_refused"))
            .await
            .map_err(err)?;
        let before = live.effects().await?;
        live.refused("mallory", request.clone(), "unknown_agent", None)
            .await?;
        let body = live
            .refused("alice", request, "unsupported", Some("purpose"))
            .await?;
        require(
            body["detail"]["class"] == "permanent",
            "purpose refusal is not permanent",
        )?;
        live.unchanged(&before).await?;
        live.s
            .configure_voice_front("agent", None)
            .await
            .map_err(err)?;
        live.open("alice", &id)
            .await
            .map_err(|e| format!("purpose refusal consumed the call_id: {e}"))?;
        live.end("alice", &id).await?;
    }
    Ok(())
}

async fn languages<S: MediaSubject>(live: &Live<'_, S>) -> Result<(), String> {
    let id = live.id("languages");
    let request = |languages: Value| {
        let mut request = live.request(&id);
        request["languages"] = languages;
        request
    };
    let before = live.effects().await?;
    for bad in [json!([]), json!(["en_ES"]), json!(vec!["en"; 9])] {
        live.refused("alice", request(bad), "invalid_params", Some("languages"))
            .await?;
    }
    live.unchanged(&before).await?;
    // Nobody speaks the second language, so it has to be left out. The repeat
    // names another one, which has to count for nothing.
    for languages in [json!(["en-ES", "qaa"]), json!(["tr-TR"])] {
        let request = request(languages);
        let body = call(live.s, "alice", TOKEN, request.clone())
            .await
            .map_err(|e| format!("{} refused: {e}", request["languages"]))?;
        live.check_answer(&request, body)?;
    }
    live.end("alice", &id).await
}

async fn unadmitted_principal<S: MediaSubject>(live: &Live<'_, S>) -> Result<(), String> {
    let id = live.id("private");
    for recorded in [false, true] {
        if recorded {
            live.open("alice", &id).await?;
        }
        let before = live.effects().await?;
        for (principal, agent) in [("mallory", "agent"), ("alice", "missing")] {
            let mut request = live.request(&id);
            request["agent_id"] = json!(agent);
            live.refused(principal, request, "unknown_agent", None)
                .await?;
            live.unchanged(&before).await?;
        }
    }
    live.end("alice", &id).await
}

async fn wrong_attach<S: MediaSubject>(live: &Live<'_, S>, name: &str) -> Result<(), String> {
    let id = live.id("bound");
    let observed = live.observed();
    let token = live.token("alice", &id).await?;
    let mut request = live.started_request(&id, &token)?;
    let mut principal = "alice";
    let code = match name {
        "realtime_token_bound_to_call" => {
            request["call_id"] = json!("wrong");
            "token_call_mismatch"
        }
        "call_started_refuses_other_principal" => {
            principal = "bob";
            "token_call_mismatch"
        }
        _ => {
            let other = live.token("alice", &live.id("other")).await?;
            request["vendor_session_id"] = json!(live.vendor_id(&other)?);
            "vendor_call_mismatch"
        }
    };
    let before = live.effects().await?;
    refusal(live.s, principal, STARTED, request, code, None).await?;
    live.unchanged(&before).await?;
    live.attach("alice", &id, &token).await?;
    live.balanced(observed, 1, 0)?;
    live.end("alice", &id).await
}

async fn within_max_ttl<S: MediaSubject>(live: &Live<'_, S>) -> Result<(), String> {
    let declared = call(live.s, "alice", "role.describe", json!({})).await?;
    let ttl = declared["token_max_ttl_ms"]
        .as_u64()
        .ok_or("missing token_max_ttl_ms")?;
    let now = live.r.now_ms();
    let admissions = calls(live.r, "route.account_for").len();
    live.r.set_admission_ttl_ms(ttl.saturating_add(1000));
    let (id, bounded_id) = (live.id("ttl"), live.id("admission-bound"));
    let token = live.token("alice", &id).await?;
    let expiry = token.expires_at_ms;
    require(
        expiry > now && expiry <= now.saturating_add(ttl),
        "token exceeds declared TTL",
    )?;
    let admission_ttl = (ttl / 2).max(1);
    live.r.set_admission_ttl_ms(admission_ttl);
    let bounded = live.token("alice", &bounded_id).await?;
    require(
        bounded.expires_at_ms > now && bounded.expires_at_ms <= now.saturating_add(admission_ttl),
        "token exceeds admission validity",
    )?;
    if !live.is_gemini() {
        // The provider attached both calls itself, so no token stays unused.
        live.end("alice", &id).await?;
        return live.end("alice", &bounded_id).await;
    }
    live.s.advance_clock(expiry - now + 1).await.map_err(err)?;
    require(
        calls(live.r, "route.account_for").len() == admissions + 2,
        "unattached admission renewed",
    )?;
    let before = live.effects().await?;
    refusal(
        live.s,
        "alice",
        STARTED,
        live.started_request(&id, &token)?,
        "token_call_mismatch",
        None,
    )
    .await?;
    live.unchanged(&before).await
}

async fn replay_after_expiry<S: MediaSubject>(live: &Live<'_, S>) -> Result<(), String> {
    let id = live.id("replay");
    let observed = live.observed();
    let token = live.open("alice", &id).await?;
    live.s
        .advance_clock(token.expires_at_ms - live.r.now_ms() + 1)
        .await
        .map_err(err)?;
    // The call's own permission may have lapsed at the same moment.
    let records = records(live.s).await?;
    require(
        records.is_empty()
            || (records.len() == 1
                && records[0]["call_id"] == id.as_str()
                && records[0]["status"] == "ended"),
        "clock advance wrote unexpected usage",
    )?;
    let before = live.effects().await?;
    live.attach("alice", &id, &token)
        .await
        .map_err(|e| format!("expired recorded attach did not replay: {e}"))?;
    live.unchanged(&before).await?;
    live.balanced(observed, 1, records.len())
}

async fn front_readiness<S: MediaSubject>(
    live: &Live<'_, S>,
    check_order: bool,
) -> Result<(), String> {
    for reason in ["fork_unsupported", "fork_refused"] {
        let id = live.id(&format!("front-{reason}"));
        let mut request = live.request(&id);
        if check_order {
            live.open("alice", &id).await?;
            request = live.request(&format!("retry-{id}"));
        }
        live.s
            .configure_voice_front("agent", Some(reason))
            .await
            .map_err(err)?;
        if check_order {
            live.refused("mallory", request.clone(), "unknown_agent", None)
                .await?;
            let mut missing_agent = request.clone();
            missing_agent["agent_id"] = json!("missing");
            live.refused("alice", missing_agent, "unknown_agent", None)
                .await?;
            let mut invalid = request.clone();
            invalid.as_object_mut().unwrap().remove("decision_id");
            live.refused("alice", invalid, "invalid_params", Some("decision_id"))
                .await?;
            let ended = live.id(&format!("ended-{reason}"));
            live.end("alice", &ended).await?;
            live.refused("alice", live.request(&ended), "call_id_reuse", None)
                .await?;
            // A recorded `openai_live` call takes no second offer. A recorded
            // `gemini_live` call does take a repeat, which renews it.
            if !live.is_gemini() {
                let mut recorded = live.request(&id);
                recorded["offer_sdp"] = json!(openai_live::offer("2"));
                live.refused("alice", recorded, "call_id_reuse", None)
                    .await?;
            }
            live.end("alice", &id).await?;
            live.call_records(&id, 1).await?;
            live.r
                .refuse_next(json!({"code":"account_hold","detail":{"until_ms":1000}}));
        }
        let before = live.effects().await?;
        let body = live
            .refused("alice", request.clone(), "front_unavailable", None)
            .await?;
        require(
            body["detail"]["reason"] == reason,
            "front refusal lost its reason",
        )?;
        require(
            body["detail"]["class"] == "permanent",
            "front refusal class",
        )?;
        live.unchanged(&before).await?;
        let retry_id = request["call_id"].as_str().ok_or("call_id missing")?;
        match live.s.open_watch("alice", retry_id).await {
            Err(e)
                if e.refusal
                    .as_ref()
                    .is_some_and(|body| body["code"] == "unknown_call") => {}
            _ => return Err("front refusal recorded a call".into()),
        }
        live.s
            .configure_voice_front("agent", None)
            .await
            .map_err(err)?;
        if check_order {
            live.refused("alice", request.clone(), "routing_refused", None)
                .await?;
        }
        live.open("alice", retry_id).await?;
        live.end("alice", retry_id).await?;
    }
    Ok(())
}

async fn scoped_by_principal<S: MediaSubject>(live: &Live<'_, S>) -> Result<(), String> {
    live.s
        .configure_principals(Principals::new(
            "reader",
            vec![Agent::new("agent", "alice")
                .with_context_readers(vec!["bob".into(), "carol".into()])],
        ))
        .await
        .map_err(err)?;
    let id = live.id("shared");
    let observed = live.observed();
    let token = live.open("alice", &id).await?;
    let before = live.effects().await?;
    live.end("bob", &id).await?;
    live.unchanged(&before)
        .await
        .map_err(|_| "foreign call_ended ended live call")?;
    // Asking for a token again names the same vendor call only while the call
    // stands; for an ended call it is refused.
    let repeat = live
        .token("alice", &id)
        .await
        .map_err(|e| format!("foreign end changed A's live call: {e}"))?;
    require(
        live.vendor_id(&repeat)? == live.vendor_id(&token)?,
        "foreign end changed A's live call",
    )?;
    live.attach("alice", &id, &token)
        .await
        .map_err(|e| format!("foreign end changed A's live call: {e}"))?;
    live.end("alice", &id).await?;
    live.call_records(&id, 1).await?;
    live.balanced(observed, 1, 1)?;
    live.open("carol", &id).await?;
    live.end("carol", &id).await?;
    let usage = live.call_records(&id, 2).await?;
    require(usage.len() == 2, "principal-scoped call usage count")?;
    let of = |principal: &str| {
        usage
            .iter()
            .find(|record| record["principal"] == principal)
            .ok_or_else(|| format!("missing {principal} call usage"))
    };
    let (alice, carol) = (of("alice")?, of("carol")?);
    for record in [alice, carol] {
        require(
            record["provider"] == "fixture" && record["model"] == live.model.as_str(),
            "principal-scoped call usage attribution",
        )?;
    }
    require(
        alice["record_id"] != carol["record_id"],
        "different principals reused a call usage record id",
    )?;
    live.balanced(observed, 2, 2)?;
    live.refused("bob", live.request(&id), "call_id_reuse", None)
        .await?;
    Ok(())
}

async fn ended_unrecorded<S: MediaSubject>(live: &Live<'_, S>) -> Result<(), String> {
    let id = live.id("never-attached");
    // On `openai_live` the token itself attaches the call, so there the call_id
    // is simply unknown.
    let token = if live.is_gemini() {
        Some(live.token("alice", &id).await?)
    } else {
        None
    };
    let before = live.effects().await?;
    live.end("alice", &id).await?;
    live.end("alice", &id).await?;
    unrecorded_end(live, &before).await?;
    if let Some(token) = token {
        refusal(
            live.s,
            "alice",
            STARTED,
            live.started_request(&id, &token)?,
            "call_id_reuse",
            None,
        )
        .await?;
    }
    live.refused("alice", live.request(&id), "call_id_reuse", None)
        .await?;
    // Past the time at which an admission left alone lapses.
    live.s
        .advance_clock(ADMISSION_TTL_MS + 1)
        .await
        .map_err(err)?;
    unrecorded_end(live, &before).await
}

/// The end of a call that was never attached writes no record. A `gemini_live`
/// call holds an admission by then, which the provider may release at once, or
/// leave to lapse without a word to routing.
async fn unrecorded_end<S: MediaSubject>(
    live: &Live<'_, S>,
    before: &Effects,
) -> Result<(), String> {
    if !live.is_gemini() {
        return live.unchanged(before).await;
    }
    let now = live.effects().await?;
    require(
        now.entries == before.entries && now.live_sessions == before.live_sessions,
        "ending an unattached call wrote usage or reached the vendor",
    )?;
    let admissions = token_admissions(live);
    let id = admissions
        .first()
        .and_then(|a| a["admission_id"].as_str())
        .ok_or("token made no admission")?;
    let sent = live.r.calls().split_off(before.routing_calls);
    require(
        sent.iter().all(|(method, v)| {
            method == "route.account_observe"
                && v["kind"] == "run_finished"
                && v["admission_id"] == id
                && v["event_id"] == format!("{id}/finished")
        }),
        "ending an unattached call sent routing something else than its release",
    )?;
    require(
        sent.len() <= 1,
        "ending an unattached call released its admission twice",
    )
}

/// A restart ended this call, so its ended answer says so.
fn ended_by_restart(answer: &Value, id: &str) -> Result<(), String> {
    let typed: CallEndedAnswer = serde_json::from_value(answer.clone()).map_err(err)?;
    let failure = typed
        .failure
        .ok_or("a call that a restart ended answered without failure")?;
    check_failure(&failure).map_err(err)?;
    require(
        typed.call_id == id && answer["status"] == "ended" && failure.code == "module_restarted",
        &format!("expected an ended answer with module_restarted, got {answer}"),
    )
}

async fn call_ends<S: MediaSubject>(live: &Live<'_, S>) -> Result<(), String> {
    let declared = call(live.s, "alice", "role.describe", json!({})).await?;
    let silence = declared["call_silence_timeout_s"]
        .as_u64()
        .ok_or("missing silence timeout")?
        * 1000;
    let observed = live.observed();
    for (i, mode) in ["explicit", "silence", "restart"].into_iter().enumerate() {
        let id = live.id(mode);
        let first = live.token("alice", &id).await?;
        let mut unused = None;
        if live.is_gemini() {
            let fresh = live.token("alice", &id).await?;
            require(
                first.token_ref != fresh.token_ref && first.token != fresh.token,
                "token query was replay-cached",
            )?;
            unused = Some(fresh);
            live.attach("alice", &id, &first).await?;
            gemini_live::report_tokens(live.s, &id, 9).await?;
        } else {
            live.vendor
                .script_live_usage(&live.vendor_id(&first)?, vendor_usage())
                .map_err(err)?;
        }
        match mode {
            "silence" => live.s.advance_clock(silence + 1).await.map_err(err)?,
            "restart" => live.s.restart().await.map_err(err)?,
            _ => live.end("alice", &id).await?,
        }
        let answer = live.ended_answer("alice", &id).await?;
        if mode == "restart" {
            ended_by_restart(&answer, &id)?;
        } else {
            require(
                answer == json!({"call_id":id,"status":"ended"}),
                "end answer",
            )?;
        }
        let records = live.call_records(&id, 1).await?;
        let stated = if live.is_gemini() {
            gemini_live::billed_input_tokens(&records[0])? == ["9"]
        } else {
            records[0]["measurements"] == vendor_usage()
        };
        require(
            records.len() == 1
                && records[0]["status"] == "ended"
                && records[0]["model"] == live.model.as_str()
                && stated,
            "end must write one vendor-stated usage record",
        )?;
        live.balanced(observed, i + 1, i + 1)?;
        let before = live.effects().await?;
        // Later answers are the same, also after a restart that found the call
        // ended already.
        for restarted in [false, true] {
            if restarted {
                live.s.restart().await.map_err(err)?;
            }
            let later = live.ended_answer("alice", &id).await?;
            require(
                later == answer,
                &format!("a later call_ended changed the ended answer: {answer} became {later}"),
            )?;
        }
        if let Some(unused) = unused {
            refusal(
                live.s,
                "alice",
                STARTED,
                live.started_request(&id, &unused)?,
                "call_id_reuse",
                None,
            )
            .await?;
        }
        live.refused("alice", live.request(&id), "call_id_reuse", None)
            .await?;
        live.unchanged(&before).await?;
    }
    Ok(())
}

/// A repeat that names another model or agent, or that a first request would be
/// refused for, is refused without any effect, and the recorded call goes on for its
/// own model and agent.
async fn repeat_other_call<S: MediaSubject>(
    live: &Live<'_, S>,
    engines: &[Engine],
) -> Result<(), String> {
    // Install the other model too, so that a request naming it isn't refused with
    // `unsupported`. Its protocol is up to the provider, which is why the request
    // offers both.
    let other_model = format!("{}-other", live.model);
    let mut installed = engines.to_vec();
    installed.push(gemini_live::engine(&other_model));
    live.s.configure_engines(installed).await.map_err(err)?;
    live.s
        .configure_principals(Principals::new(
            "reader",
            vec![
                Agent::new("agent", "alice"),
                Agent::new(OTHER_AGENT, "alice"),
            ],
        ))
        .await
        .map_err(err)?;
    live.s
        .configure_voice_front(OTHER_AGENT, None)
        .await
        .map_err(err)?;

    let id = live.id("repeat");
    let request = live.request(&id);
    // The decision and the offered protocols may differ, as long as the call's own
    // protocol is offered.
    let mut accepted = request.clone();
    accepted["decision_id"] = json!("later-decision");
    accepted["protocols"] = json!([live.protocol_name()]);
    let first = live.token("alice", &id).await?;
    let mut last = first.clone();
    // An `openai_live` call is attached as soon as its token is answered.
    let rounds: &[bool] = if live.is_gemini() {
        &[false, true]
    } else {
        &[true]
    };
    for attached in rounds {
        if *attached {
            live.attach("alice", &id, &first).await?;
            live.s.open_watch("alice", &id).await.map_err(err)?;
        }
        for (member, other, code, field) in [
            ("model", json!(other_model), "call_id_reuse", None),
            ("agent_id", json!(OTHER_AGENT), "call_id_reuse", None),
            (
                "purpose",
                json!("dictation"),
                "unsupported",
                Some("purpose"),
            ),
            (
                "protocols",
                json!(["future_protocol"]),
                "protocol_unsupported",
                None,
            ),
        ] {
            let mut changed = request.clone();
            changed[member] = other;
            let before = live.effects().await?;
            let body = live
                .refused("alice", changed, code, field)
                .await
                .map_err(|e| format!("repeat with other {member}: {e}"))?;
            require(
                body["detail"]["class"] == "permanent",
                &format!("refusal of a repeat with other {member} is not permanent"),
            )?;
            live.unchanged(&before)
                .await
                .map_err(|e| format!("repeat with other {member}: {e}"))?;
            let repeat = call(live.s, "alice", TOKEN, accepted.clone())
                .await
                .and_then(|body| live.check_answer(&accepted, body))
                .map_err(|e| format!("correct repeat after other {member}: {e}"))?;
            if live.is_gemini() {
                gemini_live::same_interaction_fresh_pass(&last, &repeat)?;
            } else {
                require(
                    repeat == first,
                    "correct repeat changed the recorded answer",
                )?;
            }
            last = repeat;
        }
    }
    require(
        !live
            .s
            .poll_watch("alice", &id)
            .await
            .map_err(err)?
            .iter()
            .any(|event| event["type"] == "ended"),
        "refused repeat ended the recorded call",
    )?;
    live.end("alice", &id).await?;
    let records = live.call_records(&id, 1).await?;
    require(
        records.len() == 1
            && records[0]["model"] == live.model.as_str()
            && records[0]["caller"]["agent_id"] == "agent",
        "refused repeat changed the recorded call's model or agent",
    )
}

/// One call's routed-model measurements, companion measurements, and whether
/// the companion billed.
type ModelUsage = (&'static str, Value, Value, bool);

async fn call_usage<S: MediaSubject>(live: &Live<'_, S>) -> Result<(), String> {
    let billed = json!([{"role":"input_audio","unit":"second","quantity":"3.125","measure":"billed","source":"vendor_reply"}]);
    let companion_model = live.companion_model.as_deref();
    let rows: Vec<ModelUsage> = if live.is_gemini() {
        // The kit's report events carry the routed model's usage only.
        vec![("reported", Value::Null, Value::Null, false)]
    } else if companion_model.is_some() {
        let tokens = json!([{"role":"input_audio","unit":"token","quantity":"120","measure":"billed","source":"vendor_reply"}]);
        let measured = json!([{"role":"input_audio","unit":"second","quantity":"3.125","measure":"observed","source":"provider_measured"}]);
        let zero = json!([{"role":"input_audio","unit":"second","quantity":"0.000","measure":"billed","source":"vendor_reply"}]);
        vec![
            ("billed", tokens, billed, true),
            ("observed", json!([]), measured, false),
            ("zero", json!([]), zero, false),
        ]
    } else {
        vec![("billed", billed, Value::Null, false)]
    };
    let observed = live.observed();
    for (i, (name, routed, companion, has_companion)) in rows.into_iter().enumerate() {
        let id = live.id(name);
        let token = live.open("alice", &id).await?;
        let session = live.vendor_id(&token)?;
        if live.is_gemini() {
            gemini_live::report_tokens(live.s, &id, 120).await?;
        } else {
            let usage = match companion_model {
                Some(model) => json!({"models":[
                    {"provider":"fixture","model":live.model,"measurements":routed},
                    {"provider":"fixture","model":model,"measurements":companion}
                ]}),
                None => routed.clone(),
            };
            live.vendor
                .script_live_usage(&session, usage)
                .map_err(err)?;
        }
        live.end("alice", &id).await?;
        let count = 1 + usize::from(has_companion);
        live.call_records(&id, count).await?;
        // Reads the whole feed, which also refuses a duplicate model for one call.
        let all = records(live.s).await?;
        let written: Vec<_> = all
            .iter()
            .filter(|record| record["call_id"] == id.as_str())
            .collect();
        require(written.len() == count, "call usage record count")?;
        if !live.is_gemini() {
            require(
                live.vendor
                    .live_sessions()
                    .iter()
                    .any(|item| item.vendor_session_id == session && item.closed),
                "the call's billed vendor session was not closed",
            )?;
        }
        let routed_record = written
            .iter()
            .find(|record| record["model"] == live.model.as_str())
            .ok_or("missing routed-model record")?;
        require(
            if live.is_gemini() {
                gemini_live::billed_input_tokens(routed_record)? == ["120"]
            } else {
                routed_record["measurements"] == routed
            },
            "routed model quantities changed",
        )?;
        if let Some(model) = companion_model.filter(|_| has_companion) {
            let companion_record = written
                .iter()
                .find(|record| record["model"] == model)
                .ok_or("missing companion-model record")?;
            require(
                companion_record["measurements"] == companion,
                "companion model quantities changed",
            )?;
            require(
                companion_record["record_id"] != routed_record["record_id"],
                "call models reused a record id",
            )?;
        }
        for record in written {
            require(
                record["status"] == "ended"
                    && record["decision_id"] == "decision"
                    && record["caller"]["agent_id"] == "agent",
                "call status, admission decision or stated-agent attribution",
            )?;
        }
        let before = feed(live.s).await?;
        live.end("alice", &id).await?;
        require(
            feed(live.s).await? == before,
            "repeat end changed call usage records",
        )?;
        live.s.restart().await.map_err(err)?;
        require(
            feed(live.s).await? == before,
            "restart changed call usage records",
        )?;
        live.balanced(observed, i + 1, i + 1)?;
    }
    Ok(())
}

async fn other_protocol_members<S: MediaSubject>(live: &Live<'_, S>) -> Result<(), String> {
    let id = live.id("members");
    live.open("alice", &id).await?;
    let (field, value) = if live.is_gemini() {
        ("video_ms", json!(1_000))
    } else {
        ("final", json!({"reports":[]}))
    };
    let mut request = json!({"call_id":id});
    request[field] = value;
    let before = live.effects().await?;
    refusal(live.s, "alice", END, request, "invalid_params", Some(field)).await?;
    live.unchanged(&before)
        .await
        .map_err(|_| "refused call_ended ended the call")?;
    live.end("alice", &id).await?;
    live.call_records(&id, 1).await?;
    Ok(())
}

/// Text that a watch or a refusal must never quote.
fn secrets(token: &TokenAnswer, live_session: bool) -> Vec<String> {
    if live_session {
        // The addresses in the kit's own offer and in the recorded answer.
        vec!["192.0.2.1".into(), "198.51.100.1".into()]
    } else {
        std::iter::once(token.token.clone())
            .chain(token.connect_url.clone())
            .collect()
    }
}

fn quotes(body: &Value, secrets: &[String]) -> bool {
    let body = body.to_string();
    secrets.iter().any(|secret| body.contains(secret))
}

async fn watch<S: MediaSubject>(live: &Live<'_, S>) -> Result<(), String> {
    let id = live.id("watch");
    let token = live.open("alice", &id).await?;
    let secrets = secrets(&token, !live.is_gemini());
    for (principal, id) in [
        ("bob", id.as_str()),
        ("mallory", id.as_str()),
        ("alice", "missing"),
    ] {
        match live.s.open_watch(principal, id).await {
            Ok(()) => return Err("watch admitted a foreign principal or unknown call".into()),
            Err(e) => {
                let body = e.refusal.ok_or("watch failed without an ERROR body")?;
                require(!quotes(&body, &secrets), "watch refusal quoted the token")?;
                require(
                    body["code"] == "unknown_call",
                    "watch refusal was not unknown_call",
                )?;
                require(
                    body["detail"]["class"].is_string(),
                    "watch refusal omitted class",
                )?;
            }
        }
    }
    live.s.open_watch("alice", &id).await.map_err(err)?;
    if live.is_gemini() {
        // An ask whose time is already up is answered at once.
        call(
            live.s,
            "alice",
            "realtime.tool_call",
            json!({"call_id":id,"tool_call_id":"watched","name":"ask",
                "arguments":{"question":"What time is it?"},"elapsed_ms":15_000}),
        )
        .await?;
    } else {
        live.vendor
            .push_tool_call(&live.vendor_id(&token)?)
            .map_err(err)?;
    }
    wait_watch(live.s, &secrets, &id, "tool_call").await?;
    live.end("alice", &id).await?;
    wait_watch(live.s, &secrets, &id, "ended").await
}

async fn wait_watch<S: MediaSubject>(
    s: &S,
    secrets: &[String],
    id: &str,
    expected: &str,
) -> Result<(), String> {
    let started = Instant::now();
    loop {
        let remaining = STATUS_POLL_TIMEOUT.saturating_sub(started.elapsed());
        let events = tokio::time::timeout(remaining, s.poll_watch("alice", id))
            .await
            .map_err(|_| format!("watch did not push {expected}"))?
            .map_err(err)?;
        let mut found = false;
        for event in events {
            let typed: WatchEvent = serde_json::from_value(event.clone()).map_err(err)?;
            cortexkit_role_media::realtime::check_watch_event(&typed).map_err(err)?;
            require(!quotes(&event, secrets), "watch push quoted the token")?;
            require(event["call_id"] == id, "watch push has the wrong call_id")?;
            require(
                event["at_ms"].as_u64().is_some(),
                "watch push omitted epoch at_ms",
            )?;
            if expected == "tool_call" && !found && event["type"] == "started" {
                continue;
            }
            require(
                !found && event["type"] == expected,
                "watch push order or type differs",
            )?;
            found = true;
        }
        if found {
            return Ok(());
        }
        if started.elapsed() >= STATUS_POLL_TIMEOUT {
            return Err(format!("watch did not push {expected}"));
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// An absent list, an empty one and one naming only other protocols all end in
/// `protocol_unsupported`, before the offer is looked at and without effect.
pub(super) async fn protocol_not_offered<S: MediaSubject>(
    s: &S,
    r: &RecordingRoutingPeer,
    vendor: &RecordingVendor,
    gemini: bool,
) -> Result<(), String> {
    let live = all(s, r, vendor)
        .into_iter()
        .find(|live| live.is_gemini() == gemini)
        .ok_or("the case ran without its model")?;
    let id = live.id("not-offered");
    let before = live.effects().await?;
    for offered in [None, Some(json!([])), Some(json!(["future_protocol"]))] {
        let mut request = live.request(&id);
        let members = request.as_object_mut().unwrap();
        members.remove("protocols");
        members.remove("offer_sdp");
        if let Some(offered) = offered {
            members.insert("protocols".into(), offered);
        }
        let body = live
            .refused("alice", request, "protocol_unsupported", None)
            .await?;
        require(
            body["detail"]
                == json!({"class":"permanent","protocol":live.protocol_name(),"model":live.model}),
            "protocol refusal did not name the requested model and its protocol",
        )?;
        live.unchanged(&before)
            .await
            .map_err(|_| "protocol refusal changed routing, usage or the vendor")?;
    }
    live.open("alice", &id).await?;
    live.end("alice", &id).await
}

/// Admissions of this protocol's calls without their renewals, oldest first.
fn token_admissions<S: MediaSubject>(live: &Live<'_, S>) -> Vec<Value> {
    calls(live.r, "route.account_for")
        .into_iter()
        .filter(|a| a["model"] == live.model.as_str() && a["mode"] != "renew")
        .collect()
}

fn renewals<S: MediaSubject>(live: &Live<'_, S>) -> usize {
    calls(live.r, "route.account_for")
        .iter()
        .filter(|a| a["model"] == live.model.as_str() && a["mode"] == "renew")
        .count()
}

/// How often `event` was observed on this admission.
fn times<S: MediaSubject>(live: &Live<'_, S>, event: &str, admission: &Value) -> usize {
    events(live.r, event)
        .iter()
        .filter(|v| v["admission_id"] == admission["admission_id"])
        .count()
}

fn scoped_keys(admissions: &[Value], id: &str) -> Result<(), String> {
    for (admission, principal) in admissions.iter().zip(["alice", "bob"]) {
        let canonical = format!("{{\"call_id\":\"{id}\",\"principal\":\"{principal}\"}}");
        require(
            admission["conversation_key"] == format!("call:{}", sha256(canonical.as_bytes())),
            "call key is not scoped by principal",
        )?;
    }
    Ok(())
}

/// The admissions of a call from its token to its release.
pub(super) async fn admission_lifecycle<S: MediaSubject>(live: &Live<'_, S>) -> Result<(), String> {
    live.r.set_admission_ttl_ms(ADMISSION_TTL_MS);
    if live.is_gemini() {
        gemini_admissions(live).await?;
    } else {
        openai_admissions(live).await?;
    }
    let before = live.r.calls().len();
    live.s.advance_clock(2_000).await.map_err(err)?;
    require(
        live.r.calls().len() == before,
        "released call kept renewing",
    )
}

/// Everything between the caller's own requests must pass without a word to
/// routing: the provider neither renews the call nor releases a token's admission,
/// and the call goes on. Nobody renews the call of `lapsing`: when it lapses, the
/// provider may finish it once, or say nothing.
async fn quiet_until<S: MediaSubject>(
    live: &Live<'_, S>,
    id: &str,
    lapsing: &Value,
    at_ms: u64,
) -> Result<(), String> {
    let finished = |live: &Live<'_, S>| times(live, "run_finished", lapsing);
    let (all, renewed) = (live.r.calls().len() - finished(live), renewals(live));
    live.s
        .advance_clock(at_ms - live.r.now_ms())
        .await
        .map_err(err)?;
    require(
        renewals(live) == renewed,
        "the provider renewed a gemini_live admission itself",
    )?;
    require(
        live.call_records(id, 0).await?.is_empty(),
        "a call the caller renewed ended with its first permission",
    )?;
    require(
        finished(live) <= 1 && live.r.calls().len() - finished(live) == all,
        "the provider started or released a call between the caller's requests",
    )
}

async fn gemini_admissions<S: MediaSubject>(live: &Live<'_, S>) -> Result<(), String> {
    let id = live.id("shared");
    let repeat = || gemini_live::renewing_repeat(live.s, live.r, live.request(&id));
    let issued = live.r.now_ms();
    let old = live.token("alice", &id).await?;
    live.token("bob", &id).await?;
    let admissions = token_admissions(live);
    require(
        admissions.len() == 2,
        "token request did not create one admission",
    )?;
    scoped_keys(&admissions, &id)?;
    let lifetime = old.expires_at_ms - issued;
    let gap = (lifetime / 4).max(1);
    quiet_until(live, &id, &admissions[1], issued + lifetime - gap).await?;
    // The second repeat must expect the pin that the first one was answered.
    let fresh = repeat().await?;
    repeat().await?;
    let renewed_at = live.r.now_ms();
    quiet_until(live, &id, &admissions[1], issued + lifetime + 1).await?;
    refusal(
        live.s,
        "alice",
        STARTED,
        live.started_request(&id, &old)?,
        "token_call_mismatch",
        None,
    )
    .await?;
    let renewed = renewals(live);
    live.attach("alice", &id, &fresh).await?;
    require(
        renewals(live) == renewed,
        "the provider renewed a gemini_live admission itself",
    )?;
    require(
        times(live, "admission_started", &admissions[0]) == 1
            && times(live, "admission_started", &admissions[1]) == 0,
        "attach did not start the call's admission",
    )?;
    // The caller renews by asking again, so the call outlives its earlier
    // permission although the provider renews nothing itself. Ask only shortly
    // before the lapse, so that a provider which renews by itself has done so by
    // then.
    let lapse = renewed_at + ADMISSION_TTL_MS;
    let left = lapse - live.r.now_ms();
    quiet_until(live, &id, &admissions[1], lapse - (left / 10).max(1)).await?;
    repeat().await?;
    quiet_until(live, &id, &admissions[1], lapse + 1).await?;
    repeat().await?;
    live.end("alice", &id).await?;
    live.call_records(&id, 1).await?;
    require(
        times(live, "run_finished", &admissions[0]) == 1,
        "ended call did not release its admission once",
    )
}

async fn openai_admissions<S: MediaSubject>(live: &Live<'_, S>) -> Result<(), String> {
    let id = live.id("shared");
    let observed = live.observed();
    live.token("alice", &id).await?;
    live.token("bob", &id).await?;
    let admissions = token_admissions(live);
    require(
        admissions.len() == 2,
        "token request did not create one admission",
    )?;
    scoped_keys(&admissions, &id)?;
    for admission in &admissions {
        require(
            times(live, "admission_started", admission) == 1,
            "attached call did not start its admission",
        )?;
    }
    live.s
        .advance_clock(ADMISSION_TTL_MS + 1)
        .await
        .map_err(err)?;
    require(renewals(live) >= 2, "attached call did not renew")?;
    require(
        live.call_records(&id, 0).await?.is_empty()
            && live.vendor.live_sessions().iter().all(|v| !v.closed),
        "a renewed call ended",
    )?;
    for principal in ["alice", "bob"] {
        live.end(principal, &id).await?;
    }
    live.call_records(&id, 2).await?;
    live.balanced(observed, 2, 2)
}
