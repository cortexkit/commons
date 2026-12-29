//! Adapter controls. Hook errors must not be converted into wire refusals.

use async_trait::async_trait;
use cortexkit_role_media::{
    bias::MediaPrivacy,
    describe::{Engine, Kind, PreferredEngine},
};
use serde_json::Value;

use crate::peers::{RecordingRoutingPeer, RecordingVendor};

#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Capabilities {
    pub has_speech_check: bool,
    pub retries_transient: bool,
    pub jobs_survive_restart: bool,
    /// Run job cases with local engines and optional, contract-checked usage records.
    pub local_provider: bool,
    /// Run the cases about live calls, and those about `gemini_live` alone, against
    /// this realtime model. Without this and `openai_live_model` they are not
    /// applicable.
    pub gemini_live_model: Option<String>,
    /// Run the cases about live calls, and those about `openai_live` alone, against
    /// this realtime model. Setting it requires forwarding the provider's vendor
    /// creates and closes to `RecordingVendor::create_live_session` and
    /// `RecordingVendor::close_live_session`, and feeding it the session's usage and
    /// requests for help from `RecordingVendor::live_usage` and
    /// `RecordingVendor::take_tool_calls`.
    pub openai_live_model: Option<String>,
    /// Also script billing for this companion model on `openai_live` calls.
    /// Without it, the vendor fixture bills only the routed model, in seconds.
    pub openai_live_companion_model: Option<String>,
    /// The provider's vendor takes work of this job kind as an asynchronous job of its
    /// own. Run the case about such a job and a restart against the engine of this kind.
    /// Setting it requires playing `ScriptStep::VendorJob` through
    /// `RecordingVendor::start_job`, `RecordingVendor::job_output` and
    /// `RecordingVendor::cancel_job`. Without it that case is not applicable.
    pub vendor_job_kind: Option<Kind>,
}

impl Capabilities {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_has_speech_check(mut self, value: bool) -> Self {
        self.has_speech_check = value;
        self
    }
    pub fn with_retries_transient(mut self, value: bool) -> Self {
        self.retries_transient = value;
        self
    }
    pub fn with_jobs_survive_restart(mut self, value: bool) -> Self {
        self.jobs_survive_restart = value;
        self
    }
    pub fn with_local_provider(mut self, value: bool) -> Self {
        self.local_provider = value;
        self
    }
    pub fn with_gemini_live_model(mut self, model: impl Into<String>) -> Self {
        self.gemini_live_model = Some(model.into());
        self
    }
    pub fn with_openai_live_model(mut self, model: impl Into<String>) -> Self {
        self.openai_live_model = Some(model.into());
        self
    }
    pub fn with_openai_live_companion_model(mut self, model: impl Into<String>) -> Self {
        self.openai_live_companion_model = Some(model.into());
        self
    }
    pub fn with_vendor_job_kind(mut self, kind: Kind) -> Self {
        self.vendor_job_kind = Some(kind);
        self
    }
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Request {
    pub method: String,
    pub params: Value,
}
impl Request {
    pub fn new(method: impl Into<String>, params: Value) -> Self {
        Self {
            method: method.into(),
            params,
        }
    }
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct SubjectError {
    pub message: String,
    /// The ERROR-frame body, absent for adapter/setup failures. [`Self::refused`]
    /// leaves `detail.causes` out: a provider may add it to every refusal
    /// (`media.refusal.class`), and no case looks at it.
    pub refusal: Option<Value>,
}
impl SubjectError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            refusal: None,
        }
    }
    /// `body` is the complete ERROR-frame body as the provider sent it.
    pub fn refused(mut body: Value) -> Self {
        if let Some(detail) = body.get_mut("detail").and_then(Value::as_object_mut) {
            detail.remove("causes");
        }
        Self {
            message: "wire refusal".into(),
            refusal: Some(body),
        }
    }
    pub fn unsupported(hook: &str) -> Self {
        Self::new(format!("subject hook {hook} is not implemented"))
    }
}
impl std::fmt::Display for SubjectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}
impl std::error::Error for SubjectError {}
pub type SubjectResult<T> = Result<T, SubjectError>;

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Agent {
    pub agent_id: String,
    pub owner: String,
    pub context_readers: Vec<String>,
}
impl Agent {
    pub fn new(agent_id: impl Into<String>, owner: impl Into<String>) -> Self {
        Self {
            agent_id: agent_id.into(),
            owner: owner.into(),
            context_readers: Vec::new(),
        }
    }
    pub fn with_context_readers(mut self, readers: Vec<String>) -> Self {
        self.context_readers = readers;
        self
    }
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Principals {
    pub usage_reader: String,
    pub agents: Vec<Agent>,
}
impl Principals {
    pub fn new(usage_reader: impl Into<String>, agents: Vec<Agent>) -> Self {
        Self {
            usage_reader: usage_reader.into(),
            agents,
        }
    }
}

/// Ordered engine events. A pause blocks a started attempt, not acceptance.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum ScriptStep {
    Output(Value),
    Failure(Value),
    Partial(Value),
    Final(Value),
    Progress(f64),
    Pause,
    /// The vendor takes the attempt as an asynchronous job of its own. The adapter's
    /// vendor calls `RecordingVendor::start_job` for the provider's request and answers it
    /// with the returned id, and answers every later question about that id from
    /// `RecordingVendor::job_output`. The attempt ends when the kit finishes the job. Only
    /// scripted with `Capabilities::vendor_job_kind`.
    VendorJob,
}

#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Script {
    pub steps: Vec<ScriptStep>,
    pub decoded_duration_ms: Option<u64>,
    pub measurements: Option<Vec<Value>>,
    pub vendor_request_id: Option<String>,
    pub speech_check: Option<bool>,
}
impl Script {
    pub fn new(steps: Vec<ScriptStep>) -> Self {
        Self {
            steps,
            ..Self::default()
        }
    }
    pub fn with_decoded_duration_ms(mut self, value: u64) -> Self {
        self.decoded_duration_ms = Some(value);
        self
    }
    pub fn with_measurements(mut self, value: Vec<Value>) -> Self {
        self.measurements = Some(value);
        self
    }
    pub fn with_vendor_request_id(mut self, value: impl Into<String>) -> Self {
        self.vendor_request_id = Some(value.into());
        self
    }
    /// True means speech was detected; false means no speech was detected.
    pub fn with_speech_check(mut self, value: bool) -> Self {
        self.speech_check = Some(value);
        self
    }
}

/// Drained stream events and the terminal transport state observed by an adapter.
/// An accepted stream closed by restart has `closed` true and no answer.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct StreamObservation {
    pub events: Vec<Value>,
    /// The unmodified terminal RESPONSE body, including the `result` envelope.
    /// STREAM_DATA events and referenced output-object contents stay unwrapped.
    pub answer: Option<Value>,
    pub closed: bool,
}
impl StreamObservation {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_events(mut self, events: Vec<Value>) -> Self {
        self.events = events;
        self
    }
    pub fn with_answer(mut self, answer: Value) -> Self {
        self.answer = Some(answer);
        self
    }
    pub fn with_closed(mut self, closed: bool) -> Self {
        self.closed = closed;
        self
    }
}

#[async_trait]
pub trait MediaSubject: Send + Sync {
    /// The principal that the provider sees when the kit opens a stream as `caller`.
    ///
    /// The provider's conversation keys are hashes over this name. An adapter overrides it when
    /// the provider admits only some callers to streams and the adapter therefore opens them
    /// under other names. Two callers must stay two principals.
    fn stream_principal(&self, caller: &str) -> String {
        caller.to_owned()
    }
    /// Set the agent head's fork readiness: None is ready; fork_unsupported means
    /// its runner lacks fork answers, and fork_refused means fork preparation was refused.
    async fn configure_voice_front(
        &self,
        _agent_id: &str,
        _unavailable_reason: Option<&str>,
    ) -> SubjectResult<()> {
        Err(SubjectError::unsupported("configure_voice_front"))
    }
    /// Subscribe to real realtime.watch pushes for an already recorded call.
    async fn open_watch(&self, _principal: &str, _call_id: &str) -> SubjectResult<()> {
        Err(SubjectError::unsupported("open_watch"))
    }
    /// Drain watch pushes without blocking; opening a watch need not replay earlier events.
    async fn poll_watch(&self, _principal: &str, _call_id: &str) -> SubjectResult<Vec<Value>> {
        Err(SubjectError::unsupported("poll_watch"))
    }
    /// Deliver an agent reply through the provider's normal voice-front reply path.
    async fn push_voice_front_reply(
        &self,
        _principal: &str,
        _call_id: &str,
        _text: &str,
    ) -> SubjectResult<()> {
        Err(SubjectError::unsupported("push_voice_front_reply"))
    }
    /// Open media.stream_transcribe; return after acceptance or an opening ERROR.
    /// Events and the terminal RESPONSE remain available through poll_stream.
    async fn open_stream(&self, _principal: &str, _params: Value) -> SubjectResult<()> {
        Err(SubjectError::unsupported("open_stream"))
    }
    #[deprecated(since = "0.2.5", note = "Send media.stream_audio through call_as")]
    async fn send_stream_frame(
        &self,
        _principal: &str,
        _stream_id: &str,
        _frame: Value,
    ) -> SubjectResult<()> {
        Err(SubjectError::unsupported("send_stream_frame"))
    }
    /// Decoded audio chunks actually forwarded to the engine, in consumption order.
    /// Chunk boundaries may differ from request boundaries.
    /// Observe the engine boundary; do not sort requests or include refused frames.
    async fn stream_audio_inputs(
        &self,
        _principal: &str,
        _stream_id: &str,
    ) -> SubjectResult<Vec<Vec<u8>>> {
        Err(SubjectError::unsupported("stream_audio_inputs"))
    }
    /// Drain events without blocking. The terminal answer, when present, remains readable.
    async fn poll_stream(
        &self,
        _principal: &str,
        _stream_id: &str,
    ) -> SubjectResult<StreamObservation> {
        Err(SubjectError::unsupported("poll_stream"))
    }
    async fn close_stream(&self, _principal: &str, _stream_id: &str) -> SubjectResult<()> {
        Err(SubjectError::unsupported("close_stream"))
    }
    /// Inject one pre-acceptance lane refusal, without imposing a lane capacity.
    /// Only realtime_lane_full is allowed; other codes return a named hook error.
    async fn refuse_next_stream(&self, _code: &str) -> SubjectResult<()> {
        Err(SubjectError::unsupported("refuse_next_stream"))
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::new()
    }
    async fn configure_engines(&self, _engines: Vec<Engine>) -> SubjectResult<()> {
        Err(SubjectError::unsupported("configure_engines"))
    }
    async fn engine_declaration(&self) -> SubjectResult<Vec<Engine>> {
        Err(SubjectError::unsupported("engine_declaration"))
    }
    /// Make exactly these engines, best first, the ones that should come before online
    /// ones: they are installed, fast enough, and the person hasn't chosen otherwise.
    /// Describe and the declaration must show them before this returns. An empty list
    /// takes all of them out. Every entry names an installed engine with `local: true`.
    ///
    /// The default says that the provider lists none, which makes the case inapplicable.
    async fn configure_preferred(&self, _preferred: Vec<PreferredEngine>) -> SubjectResult<()> {
        Err(SubjectError::unsupported("configure_preferred"))
    }
    /// The `preferred` list of the declaration that the provider publishes, in its order;
    /// empty when the member is absent. Read it from the declaration, not from describe.
    async fn preferred_declaration(&self) -> SubjectResult<Vec<PreferredEngine>> {
        Err(SubjectError::unsupported("preferred_declaration"))
    }
    /// Whether the declaration that the provider publishes has the member `preferred`, also
    /// as an empty list. A router sends `bias` to a local engine without `bias_limit` only
    /// then, and [`Self::preferred_declaration`] can't tell an empty list from an absent one.
    /// Read it from the declaration, not from describe.
    ///
    /// The default can't tell, which makes `bias_local_sends_preferred` inapplicable.
    async fn declares_preferred(&self) -> SubjectResult<bool> {
        Err(SubjectError::unsupported("declares_preferred"))
    }
    async fn configure_peers(
        &self,
        _routing: RecordingRoutingPeer,
        _vendor: RecordingVendor,
    ) -> SubjectResult<()> {
        Err(SubjectError::unsupported("configure_peers"))
    }
    async fn configure_principals(&self, _principals: Principals) -> SubjectResult<()> {
        Err(SubjectError::unsupported("configure_principals"))
    }
    /// Send a real request and return the unmodified RESPONSE body on success.
    /// Keep the `result` envelope; the runner checks it with `wire::read_reply`.
    /// Refusals use `SubjectError::refused` with the complete ERROR body.
    async fn call_as(&self, _principal: &str, _request: Request) -> SubjectResult<Value> {
        Err(SubjectError::unsupported("call_as"))
    }
    async fn configure_pack(
        &self,
        _agent_id: &str,
        _purpose: &str,
        _pack: Value,
    ) -> SubjectResult<()> {
        Err(SubjectError::unsupported("configure_pack"))
    }
    /// Set the person's media rule for one kind, where the provider reads it to
    /// enforce `media.privacy.enforced`. It holds for every agent and caller, and
    /// a queued job must see a change made while it waits. Setting a context pack
    /// is not enough, because a pack only tells callers about the rule.
    ///
    /// The default can't set it, which makes the privacy cases inapplicable.
    async fn configure_media_rule(&self, _kind: Kind, _rule: MediaPrivacy) -> SubjectResult<()> {
        Err(SubjectError::unsupported("configure_media_rule"))
    }
    async fn script_engine(&self, _model: &str, _script: Script) -> SubjectResult<()> {
        Err(SubjectError::unsupported("script_engine"))
    }
    async fn engine_inputs(&self, _model: &str) -> SubjectResult<Vec<Value>> {
        Err(SubjectError::unsupported("engine_inputs"))
    }
    async fn hold_engine(&self, _model: &str) -> SubjectResult<()> {
        Err(SubjectError::unsupported("hold_engine"))
    }
    async fn release_engine(&self, _model: &str) -> SubjectResult<()> {
        Err(SubjectError::unsupported("release_engine"))
    }
    async fn restart(&self) -> SubjectResult<()> {
        Err(SubjectError::unsupported("restart"))
    }
    /// Fire every timer due through the new time, including shared peer timers.
    async fn advance_clock(&self, _ms: u64) -> SubjectResult<()> {
        Err(SubjectError::unsupported("advance_clock"))
    }
    async fn seed_usage_entry(&self, _bytes: Vec<u8>) -> SubjectResult<()> {
        Err(SubjectError::unsupported("seed_usage_entry"))
    }
}
