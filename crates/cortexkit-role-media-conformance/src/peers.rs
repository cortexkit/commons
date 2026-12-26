//! In-process recording peers. Adapters forward their routing/vendor traffic here.

use crate::subject::{SubjectError, SubjectResult};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

/// The account and credential of every admission, and of every renewal the kit
/// didn't script otherwise.
pub(crate) const FIXTURE_ACCOUNT: &str = "fixture-account";
pub(crate) const FIXTURE_CREDENTIAL: &str = "fixture-credential";

#[derive(Clone, Debug, Default)]
struct RoutingState {
    now: u64,
    calls: Vec<(String, Value)>,
    refuse_next: Option<Value>,
    refuse_renewals: bool,
    pins: BTreeMap<String, Value>,
    other_renewal_account: Option<(String, String)>,
    admission_ttl_ms: Option<u64>,
}

#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct RecordingRoutingPeer(Arc<Mutex<RoutingState>>);
impl RecordingRoutingPeer {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn now_ms(&self) -> u64 {
        self.0.lock().unwrap().now
    }
    /// The adapter's clock hook advances this same clock before firing timers.
    pub fn advance_clock(&self, ms: u64) {
        self.0.lock().unwrap().now += ms;
    }
    pub fn calls(&self) -> Vec<(String, Value)> {
        self.0.lock().unwrap().calls.clone()
    }
    pub fn refuse_next(&self, refusal: Value) {
        self.0.lock().unwrap().refuse_next = Some(refusal);
    }
    pub fn refuse_renewals(&self, value: bool) {
        self.0.lock().unwrap().refuse_renewals = value;
    }
    /// Answer the next renewal with this account and credential. The pin in that answer
    /// is the call's present one, unchanged, so the provider's next renewal expects
    /// the same pin whether or not it kept the answer.
    pub(crate) fn answer_next_renewal_as(&self, account_id: &str, credential_id: &str) {
        self.0.lock().unwrap().other_renewal_account =
            Some((account_id.into(), credential_id.into()));
    }
    /// The pin of the latest admission or renewal granted for this conversation.
    pub(crate) fn latest_pin(&self, conversation_key: &str) -> Option<Value> {
        self.0.lock().unwrap().pins.get(conversation_key).cloned()
    }
    /// Change the validity duration of subsequent admissions and renewals.
    pub fn set_admission_ttl_ms(&self, ms: u64) {
        assert!(ms > 0, "admission TTL must be positive");
        self.0.lock().unwrap().admission_ttl_ms = Some(ms);
    }
    pub fn call(&self, method: &str, params: Value) -> SubjectResult<Value> {
        let mut state = self.0.lock().unwrap();
        state.calls.push((method.into(), params.clone()));
        if method == "route.account_observe" {
            return Ok(
                json!({"observation":{"id":params["event_id"],"duplicate":false,"bound":true,"effects":[]}}),
            );
        }
        if method != "route.account_for" {
            return Err(SubjectError::new("unknown routing method"));
        }
        if params["mode"] == "renew" && state.refuse_renewals {
            return Err(SubjectError::refused(
                json!({"code":"account_hold", "message":"fixture hold", "detail":{"until_ms": state.now + 1_000}}),
            ));
        }
        if let Some(refusal) = state.refuse_next.take() {
            return Err(SubjectError::refused(refusal));
        }
        let id = params["admission_id"]
            .as_str()
            .ok_or_else(|| SubjectError::new("missing admission_id"))?;
        let key = params["conversation_key"]
            .as_str()
            .ok_or_else(|| SubjectError::new("missing conversation_key"))?;
        if params["mode"] == "renew" {
            let previous = state
                .pins
                .get(key)
                .ok_or_else(|| SubjectError::new("renewal has no pin"))?;
            if params["expected_pin"]
                != json!({"id":previous["id"],"generation":previous["generation"]})
            {
                return Err(SubjectError::new(
                    "renewal expected_pin is not the latest pin",
                ));
            }
        }
        let other_account = (params["mode"] == "renew")
            .then(|| state.other_renewal_account.take())
            .flatten();
        let ttl = state.admission_ttl_ms.unwrap_or(1_000);
        let mut pin = json!({"id":format!("pin:{key}"),"generation":state.calls.len(),
            "affinity_expires_at_ms":state.now + 10_000,"admission_valid_until_ms":state.now + ttl,
            "lease_valid_until_ms":state.now + ttl,"mode":params.get("mode").cloned().unwrap_or(json!("admit"))});
        let mut account = (FIXTURE_ACCOUNT.to_string(), FIXTURE_CREDENTIAL.to_string());
        if let Some(other) = other_account {
            pin = state.pins[key].clone();
            account = other;
        }
        state.pins.insert(key.into(), pin.clone());
        Ok(json!({"admission":{"id":id,"state":"admitted"},
            "account":{"provider":params["provider"],"account_id":account.0,"credential_id":account.1,"method":"api_key"},
            "pin":pin,"reason":{"code":"decision","decision_id":params.get("decision_id").cloned().unwrap_or(json!("allocation")),"policy_version":"fixture","quota_age_band":"fresh"}}))
    }
}

#[derive(Debug, Default)]
struct VendorState {
    live_usage: BTreeMap<String, Value>,
    tool_calls: BTreeMap<String, usize>,
    live_sessions: Vec<LiveSession>,
    jobs: Vec<VendorJob>,
}

impl VendorState {
    fn job(&mut self, hook: &str, vendor_job_id: &str) -> SubjectResult<&mut VendorJob> {
        self.jobs
            .iter_mut()
            .find(|job| job.vendor_job_id == vendor_job_id)
            .ok_or_else(|| SubjectError::new(format!("{hook}: unknown vendor job")))
    }

    fn require_session(&self, hook: &str, vendor_session_id: &str) -> SubjectResult<()> {
        if self
            .live_sessions
            .iter()
            .any(|session| session.vendor_session_id == vendor_session_id)
        {
            Ok(())
        } else {
            Err(SubjectError::new(format!("{hook}: unknown session")))
        }
    }
}

/// One `openai_live` vendor session a provider created through
/// [`RecordingVendor::create_live_session`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LiveSession {
    pub vendor_session_id: String,
    /// Lowercase hex SHA-256 of the offer the session was created from; the
    /// offer itself is not kept.
    pub offer_sha256: String,
    pub closed: bool,
}
/// One asynchronous job a provider started through [`RecordingVendor::start_job`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct VendorJob {
    pub vendor_job_id: String,
    /// The finished work. `None` while the job runs, and for good once it was cancelled.
    pub output: Option<Value>,
    pub cancelled: bool,
}

/// Synthetic sessions only; no real token is stored or printed.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct RecordingVendor(Arc<Mutex<VendorState>>);
impl RecordingVendor {
    pub fn new() -> Self {
        Self::default()
    }
    /// Queue a synthetic request for help on a session made by
    /// [`Self::create_live_session`].
    pub fn push_tool_call(&self, vendor_session_id: &str) -> SubjectResult<()> {
        let mut state = self.0.lock().unwrap();
        state.require_session("push_tool_call", vendor_session_id)?;
        *state
            .tool_calls
            .entry(vendor_session_id.into())
            .or_default() += 1;
        Ok(())
    }
    /// Drain the queued requests for help. An adapter feeds each one to its
    /// provider as the vendor's own event on that session.
    pub fn take_tool_calls(&self, vendor_session_id: &str) -> usize {
        self.0
            .lock()
            .unwrap()
            .tool_calls
            .remove(vendor_session_id)
            .unwrap_or(0)
    }
    /// The vendor create of an `openai_live` call. An adapter forwards every
    /// session its provider creates from a caller's offer here and answers the
    /// returned `(vendor_session_id, answer_sdp)`. Every call records one session,
    /// so a provider that creates a second session for one call shows up in
    /// [`Self::live_sessions`]. The answer SDP is synthetic and names only a
    /// documentation address.
    pub fn create_live_session(&self, offer_sdp: &str) -> SubjectResult<(String, String)> {
        if offer_sdp.is_empty() {
            return Err(SubjectError::new("create_live_session: empty offer"));
        }
        let mut state = self.0.lock().unwrap();
        let n = state.live_sessions.len() + 1;
        let id = format!("kit-live-session-{n}");
        state.live_sessions.push(LiveSession {
            vendor_session_id: id.clone(),
            offer_sha256: crate::fixtures::sha256(offer_sdp.as_bytes()),
            closed: false,
        });
        let answer = format!(
            "v=0\r\no=- {n} 1 IN IP4 198.51.100.1\r\ns=kit-live\r\nt=0 0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\nc=IN IP4 198.51.100.1\r\n"
        );
        Ok((id, answer))
    }
    /// The vendor close of an `openai_live` session. An adapter forwards here
    /// when its provider ends the session.
    pub fn close_live_session(&self, vendor_session_id: &str) -> SubjectResult<()> {
        let mut state = self.0.lock().unwrap();
        let session = state
            .live_sessions
            .iter_mut()
            .find(|session| session.vendor_session_id == vendor_session_id)
            .ok_or_else(|| SubjectError::new("close_live_session: unknown session"))?;
        session.closed = true;
        Ok(())
    }
    /// The vendor takes one attempt as an asynchronous job and names it. An adapter calls
    /// this for every request of its provider that starts new work, and for nothing else:
    /// each call records a job that the vendor would bill, so a provider that sends the
    /// same work twice shows up in [`Self::jobs`].
    pub fn start_job(&self) -> String {
        let mut state = self.0.lock().unwrap();
        let id = format!("kit-vendor-job-{}", state.jobs.len() + 1);
        state.jobs.push(VendorJob {
            vendor_job_id: id.clone(),
            output: None,
            cancelled: false,
        });
        id
    }
    /// The provider asks how a job is getting on, also after a restart: `None` while it
    /// runs or when it was cancelled, else the finished engine output.
    pub fn job_output(&self, vendor_job_id: &str) -> SubjectResult<Option<Value>> {
        let mut state = self.0.lock().unwrap();
        Ok(state.job("job_output", vendor_job_id)?.output.clone())
    }
    /// The provider cancels a job at the vendor. A finished job stays finished.
    pub fn cancel_job(&self, vendor_job_id: &str) -> SubjectResult<()> {
        let mut state = self.0.lock().unwrap();
        let job = state.job("cancel_job", vendor_job_id)?;
        job.cancelled = job.output.is_none();
        Ok(())
    }
    /// Every asynchronous job started so far, in the order of their starts.
    pub fn jobs(&self) -> Vec<VendorJob> {
        self.0.lock().unwrap().jobs.clone()
    }
    /// The vendor finishes everything that still runs.
    pub(crate) fn finish_jobs(&self, output: &Value) {
        for job in &mut self.0.lock().unwrap().jobs {
            if !job.cancelled && job.output.is_none() {
                job.output = Some(output.clone());
            }
        }
    }
    /// Script what the vendor bills for a session made by
    /// [`Self::create_live_session`]: a measurement array for the routed model, or
    /// `{ "models": [{ "provider": ..., "model": ..., "measurements": [...] }] }`
    /// for billing by model.
    pub fn script_live_usage(&self, vendor_session_id: &str, usage: Value) -> SubjectResult<()> {
        let mut state = self.0.lock().unwrap();
        state.require_session("script_live_usage", vendor_session_id)?;
        state.live_usage.insert(vendor_session_id.into(), usage);
        Ok(())
    }
    /// The scripted usage, which an adapter feeds to its provider as the vendor's
    /// usage report when the session ends. None means the vendor reported none.
    pub fn live_usage(&self, vendor_session_id: &str) -> Option<Value> {
        self.0
            .lock()
            .unwrap()
            .live_usage
            .get(vendor_session_id)
            .cloned()
    }
    /// Every `openai_live` session created so far, in creation order.
    pub fn live_sessions(&self) -> Vec<LiveSession> {
        self.0.lock().unwrap().live_sessions.clone()
    }
}
