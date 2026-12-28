//! Drive the named conformance cases against a scripted runner with its own
//! route handling, router gates and model-request journal.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use cortexkit_role_harness::{
    Harness, HarnessError, KillPoint, KillReport, PointDeclaration, RouteStamp, Trigger,
};
use cortexkit_role_llm_runner::{
    capabilities as groups,
    head_selection::{ModelChangeCosts, ModelFrom, PlanModel},
    ops,
    read::HeadModel,
    send::SendReply,
    session_change::{RefreshReply, RelaunchRefreshRequest},
    REQUIRED_OPS,
};
use cortexkit_role_llm_runner_conformance::{
    progress::SuiteOptions, run_suite_with, Capability, CaseOutcome, LlmRunnerSubject,
    MidRunModelFixture, MidRunModelIngress as Ingress, MidRunModelStage as Stage,
    ModelRequestObservation, PlanNotesFixture, Reply, RouteFailure, RunnerRoute, Script,
    ScriptedPart, ScriptedTurn, SubscribeOutcome, CASES, SCRIPTED_TOOL,
};
use serde_json::{json, Map, Value};
use subc_protocol::ErrorBody;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    LateEvent,
    SwitchBeforeEnd,
    UseStaleBasis,
    UseNoBasis,
    IgnoreChangeOfMind,
    ResetMoment,
    EmitTakeBack,
    LeakPlan,
    ReuseOldAdmission,
    ReleaseStartedAdmission,
    KeepWaiting,
    EndWait,
    LoseChangedEvent,
    RetryUnknown,
    RestartAdmission,
    KeepOvertaken,
    AskForFreeChange,
    IgnoreExplicitSend,
    RelabelRows,
    /// No fault: the display rows have the provider before the model.
    RowsWithProvider,
    RowsWithOtherProvider,
}

const OLD: &str = "quartz";
const NEW: &str = "slate";
const THIRD: &str = "mica";
const OLD_TOOL: &str = "sample_tool_before_refresh";
const NOTE: &str = "The outline changed.";
const NEW_TEXT: &str = "Write an outline before answering.";

fn selection(id: &str) -> PlanModel {
    PlanModel::new("example-models", id)
}

fn model(value: &Value) -> &str {
    value["model"].as_str().unwrap_or(OLD)
}

fn causes() -> Value {
    json!([{"group":"account","code":"not_offered","module":"sample","values":{}}])
}

fn missing() -> HarnessError {
    HarnessError::new("fake did not observe the staged boundary")
}

type Shared = Arc<Mutex<Session>>;
struct Fake {
    sessions: Mutex<BTreeMap<String, Shared>>,
    fault: Option<Fault>,
    declared: bool,
    has_fixture: bool,
}

impl Fake {
    fn new(fault: Option<Fault>) -> Self {
        Self {
            sessions: Mutex::default(),
            fault,
            declared: true,
            has_fixture: true,
        }
    }

    fn session(&self, name: &str) -> Shared {
        self.sessions
            .lock()
            .unwrap()
            .entry(name.into())
            .or_insert_with(|| Arc::new(Mutex::new(Session::new(self.fault))))
            .clone()
    }
}

struct Session {
    fault: Option<Fault>,
    script: VecDeque<ScriptedTurn>,
    head: String,
    running: String,
    explicit: bool,
    phase: &'static str,
    run: u32,
    admitted: String,
    next_id: u32,
    moment: ModelFrom,
    generation: u64,
    receipts: BTreeMap<u64, RefreshReply>,
    failure: bool,
    note: bool,
    hold_response: bool,
    awaiting_response: bool,
    held_tool: Option<Value>,
    stages: BTreeMap<String, Stage>,
    pending_admission: Option<String>,
    stopped: bool,
    events: Vec<Value>,
    rows: Vec<Value>,
    observations: Vec<ModelRequestObservation>,
    ingress: Vec<Ingress>,
}

impl Session {
    fn new(fault: Option<Fault>) -> Self {
        Self {
            fault,
            script: VecDeque::new(),
            head: OLD.into(),
            running: OLD.into(),
            explicit: false,
            phase: "unknown",
            run: 0,
            admitted: String::new(),
            next_id: 0,
            moment: ModelFrom::NextRun,
            generation: 0,
            receipts: BTreeMap::new(),
            failure: false,
            note: false,
            hold_response: false,
            awaiting_response: false,
            held_tool: None,
            stages: BTreeMap::new(),
            pending_admission: None,
            stopped: false,
            events: Vec::new(),
            rows: Vec::new(),
            observations: Vec::new(),
            ingress: Vec::new(),
        }
    }

    fn faulty(&self, fault: Fault) -> bool {
        self.fault == Some(fault)
    }

    fn run_id(&self) -> String {
        format!("run-{}", self.run)
    }

    fn active(&self) -> bool {
        matches!(self.phase, "active" | "paused")
    }

    fn follows(&self) -> bool {
        self.active() && (!self.explicit || self.faulty(Fault::IgnoreExplicitSend))
    }

    fn basis(&self) -> String {
        format!("{}-{}", self.run_id(), self.running)
    }

    fn admission(&mut self, model: &str, in_turn: bool) -> String {
        self.next_id += 1;
        let id = format!("admission-{}", self.next_id);
        self.ingress.push(Ingress::admission(
            self.run_id(),
            &id,
            selection(model),
            in_turn.then(|| "never".into()),
        ));
        id
    }

    fn event(&mut self, event: Value) {
        self.events
            .push(json!({"kind":"control","seq":self.events.len()+1,"event":event}));
    }

    fn change(&self) -> Option<Value> {
        if !self.follows() || self.head == self.running {
            return None;
        }
        let mut change =
            json!({"running":selection(&self.running),"from":self.moment,"since_ms":1234});
        if self.failure {
            change["failed"] = json!({"at_ms":1235,"causes":causes()});
        }
        Some(change)
    }

    fn start(&mut self, body: &Value) -> Reply {
        if let Some(plan) = body.get("plan") {
            self.head = model(&plan["model"]).into();
        }
        self.run += 1;
        self.phase = "active";
        self.failure = false;
        self.explicit = body["fixture_model"].is_string();
        self.running = body["fixture_model"].as_str().unwrap_or(&self.head).into();
        let model = self.running.clone();
        let run = self.run_id();
        self.admitted = self.admission(&model, false);
        if self.stages.remove(&model) == Some(Stage::WaitForAccount) {
            self.phase = "paused";
        } else {
            self.dispatch(None);
        }
        Reply::Response(json!(SendReply::new("accepted").with_run_id(run)))
    }

    fn refresh(&mut self, body: Value) -> Reply {
        let request: RelaunchRefreshRequest = serde_json::from_value(body).unwrap();
        if let Some(reply) = self.receipts.get(&request.generation) {
            return Reply::Response(json!(reply));
        }
        // A runner may refuse a plan member that it doesn't know, so no case sends one.
        if let Some(name) = request
            .plan
            .keys()
            .find(|name| !["fixture", "model", "interactive"].contains(&name.as_str()))
        {
            let mut error = ErrorBody::new("invalid_params", "unknown plan member");
            error.detail = Some(json!({"field": format!("plan.{name}")}));
            return Reply::Error(error);
        }
        let next = model(&request.plan["model"]);
        let requested = request.model_from;
        if requested.is_some() && (next != self.head || !self.faulty(Fault::IgnoreChangeOfMind)) {
            self.moment = if requested == Some(ModelFrom::NextStep)
                && self.follows()
                && match &request.model_basis {
                    Some(basis) => basis == &self.basis() || self.faulty(Fault::UseStaleBasis),
                    None => self.faulty(Fault::UseNoBasis),
                } {
                ModelFrom::NextStep
            } else {
                ModelFrom::NextRun
            };
        } else if requested.is_none() && (next != self.head || self.faulty(Fault::ResetMoment)) {
            self.moment = ModelFrom::NextRun;
        }
        if next == self.running && next != self.head && self.faulty(Fault::EmitTakeBack) {
            self.event(
                json!({"type":"model_changed","run_id":self.run_id(),"model":selection(next)}),
            );
        }
        self.head = next.into();
        self.note = request.system_note.is_some();
        self.generation = request.generation;
        let mut reply = RefreshReply::new(
            cortexkit_role_llm_runner::baseline::PendingChange {
                generation: self.generation,
                policy: request.policy,
            },
            self.active(),
            !self.note,
        );
        reply.model_from = requested.map(|_| self.moment);
        self.receipts.insert(self.generation, reply.clone());
        if self.phase == "paused" && !self.faulty(Fault::KeepWaiting) {
            self.step();
        }
        Reply::Response(json!(reply))
    }

    fn step(&mut self) {
        if !self.follows()
            || self.running == self.head
            || self.failure
            || (self.moment == ModelFrom::NextRun && !self.faulty(Fault::SwitchBeforeEnd))
        {
            self.dispatch(None);
            return;
        }
        let next = self.head.clone();
        let run = self.run_id();
        let prior = self.admitted.clone();
        let original = self.running.clone();
        let id = self.admission(&next, true);
        match self.stages.remove(&next) {
            Some(Stage::HoldAdmission) => self.pending_admission = Some(id),
            Some(Stage::RefuseAdmission) => {
                self.ingress.push(Ingress::account_release(&run, &id));
                self.fail_change(&next);
                if self.faulty(Fault::EndWait) {
                    self.phase = "error";
                }
            }
            Some(Stage::StopBeforeRequest) => {
                self.stopped = true;
                self.pending_admission = Some(id);
            }
            Some(Stage::RefuseUnchargedRequest) => {
                self.ingress
                    .push(Ingress::model_request(&run, &id, selection(&next)));
                if self.faulty(Fault::ReleaseStartedAdmission) {
                    self.ingress.push(Ingress::account_release(&run, &id));
                } else {
                    self.ingress.push(Ingress::run_finished(&run, &id));
                }
                self.fail_change(&next);
                if !self.faulty(Fault::ReuseOldAdmission) {
                    self.admitted = self.admission(&original, false);
                }
                self.dispatch(None);
            }
            Some(Stage::LoseRequestOutcome) => {
                self.ingress
                    .push(Ingress::model_request(&run, &id, selection(&next)));
                self.ingress.push(Ingress::run_finished(&run, &prior));
                if self.faulty(Fault::RetryUnknown) {
                    self.running.clone_from(&next);
                    self.changed();
                    self.running = original;
                    self.dispatch(None);
                    self.running = next;
                } else {
                    self.admitted = id;
                    self.running = next;
                    if !self.faulty(Fault::LoseChangedEvent) {
                        self.changed();
                    }
                    self.phase = "error";
                }
            }
            _ => self.take_over(next, id),
        }
    }

    fn fail_change(&mut self, next: &str) {
        self.failure = true;
        self.moment = ModelFrom::NextRun;
        self.event(json!({"type":"model_change_failed","run_id":self.run_id(),"model":selection(next),"causes":causes()}));
    }

    fn changed(&mut self) {
        self.event(
            json!({"type":"model_changed","run_id":self.run_id(),"model":selection(&self.running)}),
        );
    }

    fn take_over(&mut self, next: String, id: String) {
        let in_use = self.phase != "paused";
        let prior = std::mem::replace(&mut self.admitted, id);
        self.running = next;
        self.phase = "active";
        self.dispatch(Some((prior, in_use)));
    }

    fn dispatch(&mut self, changed: Option<(String, bool)>) {
        let run = self.run_id();
        let model = selection(&self.running);
        self.ingress
            .push(Ingress::model_request(&run, &self.admitted, model.clone()));
        let leaking = self.note && self.head != self.running && self.faulty(Fault::LeakPlan);
        let mut request =
            ModelRequestObservation::new(if leaking || self.note && self.head == self.running {
                vec![SCRIPTED_TOOL.into()]
            } else {
                vec![SCRIPTED_TOOL.into(), OLD_TOOL.into()]
            });
        request.model = Some(HeadModel::new(model.provider, model.model));
        request.system_text = Some(if leaking {
            vec![NEW_TEXT.into(), NOTE.into()]
        } else {
            vec![]
        });
        self.observations.push(request);
        if let Some((prior, in_use)) = changed {
            let end = if in_use {
                Ingress::run_finished(&run, prior)
            } else {
                Ingress::account_release(&run, prior)
            };
            self.ingress.push(end);
            if !self.faulty(Fault::LateEvent) {
                self.changed();
            }
        }
        if std::mem::take(&mut self.hold_response) {
            self.awaiting_response = true;
        } else {
            self.answer();
        }
    }

    fn answer(&mut self) {
        let Some(answer) = self.script.pop_front() else {
            self.phase = "completed";
            return;
        };
        let ordinal = self.rows.len() + 1;
        let mid = format!("message-{ordinal}");
        self.event(json!({"type":"message_started","mid":mid}));
        if self.faulty(Fault::LateEvent) && self.running == NEW {
            self.changed();
        }
        let mut texts = Vec::new();
        let mut tool = false;
        for part in answer.parts {
            match part {
                ScriptedPart::Text(text) => texts.push(text),
                ScriptedPart::ToolCall(call) => {
                    tool = true;
                    self.event(json!({"type":"tool_started","mid":mid,"tool_call_id":call.tool_call_id,"name":call.tool,"arguments":call.arguments.to_string()}));
                    if call.hold {
                        self.held_tool = Some(call.arguments);
                    }
                }
                _ => panic!("the model change fixture only uses text and calls"),
            }
        }
        self.rows.push(json!({"ordinal":ordinal,"mid":mid,"written_at":1000+ordinal,"row":{"role":"assistant","text":texts.join("\n"),"parts":[],"model":self.running}}));
        if !tool {
            self.phase = "completed";
        } else if self.held_tool.is_none() {
            self.step();
        }
    }
}

struct Route {
    session: Shared,
    declared: bool,
}

fn description(declared: bool) -> Value {
    let mut capabilities = vec![
        groups::PLANS,
        groups::HEAD_SELECTION,
        groups::SESSION_CHANGE,
        groups::PLAN_NOTES,
        groups::LIVE_EVENTS,
        groups::HISTORY_DISPLAY,
        groups::HOST_HISTORY,
        groups::TRANSCRIPT_READS,
        groups::RUN_OPS,
    ];
    if declared {
        capabilities.push(groups::MID_RUN_MODEL);
    }
    let mut operations = BTreeSet::from_iter(REQUIRED_OPS.iter().copied());
    for group in &capabilities {
        operations.extend(groups::group_ops(group).unwrap_or_default());
    }
    json!({"majors":[{"version":"llm-runner/v1","stability":"alpha","ops":operations}],
        "implementation_version":"example","capabilities":capabilities,"session_capabilities_from":"baseline",
        "max_bytes":{"default":65536,"maximum":131072}})
}

#[async_trait]
impl RunnerRoute for Route {
    async fn request(&self, method: &str, body: Value) -> Result<Reply, RouteFailure> {
        let mut state = self.session.lock().unwrap();
        let response = match method {
            ops::ROLE_DESCRIBE => description(self.declared),
            ops::SESSION_SEND => return Ok(state.start(&body)),
            ops::SESSION_REFRESH => return Ok(state.refresh(body)),
            ops::SESSION_BASELINE => {
                json!({"state":"ready","baseline":{"items":[],"tool_names":[SCRIPTED_TOOL, OLD_TOOL],"composition_digest":"sample-plan","accepted_generation":state.generation,"session_capabilities":{"mid_run_model":true}}})
            }
            ops::SESSION_MODEL_CHANGE_COSTS => {
                let mut quote = ModelChangeCosts::new(
                    selection(&state.running),
                    selection(model(&body["model"])),
                    vec![],
                    vec![],
                );
                if state.follows() {
                    quote = quote.with_running_run(
                        state.run_id(),
                        state.basis(),
                        state.faulty(Fault::AskForFreeChange),
                    );
                }
                json!(quote)
            }
            ops::SESSION_HEAD => {
                let mut head = json!({"history_version":0,"incarnation":"fixture","model":selection(&state.head),
                    "first_ordinal":1,"updated_at":1000+state.rows.len(),
                    "last_run_state":{"run_id":state.run_id(),"state":state.phase}});
                if !state.rows.is_empty() {
                    head["last_ordinal"] = json!(state.rows.len());
                }
                if let Some(change) = state.change() {
                    head["model_change"] = change;
                }
                head
            }
            ops::RUN_STATUS => {
                let mut status = json!({"state":state.phase});
                if let Some(change) = state.change() {
                    status["model_change"] = change;
                }
                status
            }
            ops::SESSION_HISTORY => {
                let mut entries = state.rows.clone();
                if state.faulty(Fault::RelabelRows) {
                    for row in &mut entries {
                        row["row"]["model"] = json!(state.head);
                    }
                }
                let provider = match state.fault {
                    Some(Fault::RowsWithProvider) => Some("example-models"),
                    Some(Fault::RowsWithOtherProvider) => Some("other-models"),
                    _ => None,
                };
                if let Some(provider) = provider {
                    for row in &mut entries {
                        let id = row["row"]["model"].as_str().unwrap().to_owned();
                        row["row"]["model"] = json!(format!("{provider}/{id}"));
                    }
                }
                json!({"history_version":0,"incarnation":"fixture","messages":entries})
            }
            _ => {
                return Err(RouteFailure::new(format!(
                    "test runner does not implement {method}"
                )))
            }
        };
        Ok(Reply::Response(response))
    }

    async fn subscribe(&self, _: Value) -> Result<SubscribeOutcome, RouteFailure> {
        Ok(SubscribeOutcome::Events(
            self.session.lock().unwrap().events.clone(),
        ))
    }
}

#[async_trait]
impl Harness for Fake {
    type Handle = PathBuf;
    type Route = Route;

    fn declared_points(&self) -> Vec<PointDeclaration> {
        Vec::new()
    }

    async fn spawn(&self, root: &Path) -> Result<Self::Handle, HarnessError> {
        Ok(root.to_owned())
    }

    async fn route(
        &self,
        handle: &Self::Handle,
        stamp: &RouteStamp,
    ) -> Result<Self::Route, HarnessError> {
        self.session_route(handle, "describe", stamp).await
    }

    async fn kill_at(
        &self,
        _: Self::Handle,
        _: &KillPoint,
        _: Trigger<'_>,
    ) -> Result<KillReport, HarnessError> {
        Err(HarnessError::new("no crash cut"))
    }

    async fn restart(&self, root: &Path) -> Result<Self::Handle, HarnessError> {
        for session in self.sessions.lock().unwrap().values() {
            let mut state = session.lock().unwrap();
            if std::mem::take(&mut state.stopped) {
                let model = state.head.clone();
                let mut id = state.pending_admission.take().ok_or_else(missing)?;
                if state.faulty(Fault::RestartAdmission) {
                    id = state.admission(&model, true);
                }
                state.take_over(model, id);
            }
        }
        Ok(root.to_owned())
    }
}

#[async_trait]
impl LlmRunnerSubject for Fake {
    fn runner_id(&self) -> &str {
        "example-runner"
    }

    fn tool_provider_module(&self) -> String {
        "example-tools".into()
    }

    async fn tool_invocations(&self, arguments: &Value) -> usize {
        let arguments = arguments.to_string();
        self.sessions
            .lock()
            .unwrap()
            .values()
            .map(|session| {
                session
                    .lock()
                    .unwrap()
                    .events
                    .iter()
                    .filter(|frame| {
                        frame["event"]["type"] == "tool_started"
                            && frame["event"]["arguments"] == arguments
                    })
                    .count()
            })
            .sum()
    }

    fn capabilities(&self) -> BTreeSet<Capability> {
        use Capability::*;
        BTreeSet::from([
            Queue,
            TranscriptReads,
            RunOps,
            RunToolCalls,
            Streaming,
            LiveEvents,
            HistoryDisplay,
            HoldToolCalls,
        ])
    }

    fn owner_stamp(&self) -> RouteStamp {
        RouteStamp {
            principal: "sample-owner".into(),
            scope: None,
        }
    }
    fn stranger_stamp(&self) -> RouteStamp {
        RouteStamp {
            principal: "sample-reader".into(),
            scope: None,
        }
    }

    async fn session_route(
        &self,
        _: &Self::Handle,
        name: &str,
        _: &RouteStamp,
    ) -> Result<Route, HarnessError> {
        Ok(Route {
            session: self.session(name),
            declared: self.declared,
        })
    }

    fn send_fields(&self, _: &str, first: bool) -> Map<String, Value> {
        if first {
            Map::from_iter([("plan".into(), json!({"fixture":1}))])
        } else {
            Map::new()
        }
    }

    fn plan_notes_fixture(&self) -> Option<PlanNotesFixture> {
        Some(PlanNotesFixture::new(
            Map::from_iter([("fixture".into(), json!(2))]),
            NOTE,
            NEW_TEXT,
            OLD_TOOL,
        ))
    }

    async fn mid_run_model_fixture(
        &self,
        _: &str,
    ) -> Result<Option<MidRunModelFixture>, HarnessError> {
        Ok(self.has_fixture.then(|| {
            MidRunModelFixture::new(selection(OLD), selection(NEW), selection(THIRD))
                .with_explicit_selection(Map::from_iter([("fixture_model".into(), json!(OLD))]))
        }))
    }

    async fn stage_mid_run_model(
        &self,
        name: &str,
        model: &PlanModel,
        stage: Stage,
    ) -> Result<bool, HarnessError> {
        let shared = self.session(name);
        let mut state = shared.lock().unwrap();
        match stage {
            Stage::AwaitStop => {
                if !state.stopped {
                    return Err(missing());
                }
            }
            Stage::ReleaseAdmission => {
                let id = state.pending_admission.take().ok_or_else(missing)?;
                if state.head == model.model || state.faulty(Fault::KeepOvertaken) {
                    state.take_over(model.model.clone(), id);
                } else {
                    let run = state.run_id();
                    state.ingress.push(Ingress::account_release(run, id));
                    state.step();
                }
            }
            _ => {
                state.stages.insert(model.model.clone(), stage);
            }
        }
        Ok(true)
    }

    async fn mid_run_model_ingress(
        &self,
        name: &str,
    ) -> Result<Option<Vec<Ingress>>, HarnessError> {
        Ok(Some(self.session(name).lock().unwrap().ingress.clone()))
    }

    async fn model_requests(
        &self,
        name: &str,
    ) -> Result<Vec<ModelRequestObservation>, HarnessError> {
        Ok(self.session(name).lock().unwrap().observations.clone())
    }

    async fn install_script(&self, name: &str, script: Script) -> Result<(), HarnessError> {
        self.session(name).lock().unwrap().script = script.turns.into();
        Ok(())
    }

    async fn hold_next_model_step(&self, name: &str) -> Result<(), HarnessError> {
        self.session(name).lock().unwrap().hold_response = true;
        Ok(())
    }

    async fn await_model_step(&self, name: &str) -> Result<(), HarnessError> {
        self.session(name)
            .lock()
            .unwrap()
            .awaiting_response
            .then_some(())
            .ok_or_else(missing)
    }

    async fn release_model_step(&self, name: &str) -> Result<(), HarnessError> {
        let shared = self.session(name);
        let mut state = shared.lock().unwrap();
        if !std::mem::take(&mut state.awaiting_response) {
            return Err(missing());
        }
        state.answer();
        Ok(())
    }

    async fn await_tool_call(&self, arguments: &Value) -> Result<(), HarnessError> {
        self.sessions
            .lock()
            .unwrap()
            .values()
            .any(|session| session.lock().unwrap().held_tool.as_ref() == Some(arguments))
            .then_some(())
            .ok_or_else(missing)
    }

    async fn release_tool_call(&self, arguments: &Value) -> Result<(), HarnessError> {
        for session in self.sessions.lock().unwrap().values() {
            let mut state = session.lock().unwrap();
            if state.held_tool.as_ref() == Some(arguments) {
                state.held_tool = None;
                state.step();
                return Ok(());
            }
        }
        Err(missing())
    }

    async fn pause(&self) {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn mid_run_model_reference_runner_passes_all_named_cases() {
    let subject = Fake::new(None);
    let dir = tempfile::tempdir().unwrap();
    let report = run_suite_with(
        &subject,
        dir.path(),
        SuiteOptions::new().only(|name| name.starts_with("mid_run_model_")),
    )
    .await
    .unwrap();
    let cases: Vec<_> = CASES
        .iter()
        .filter(|case| case.name.starts_with("mid_run_model_"))
        .collect();
    assert_eq!(cases.len(), 17);
    for case in cases {
        assert_eq!(
            report.outcome(case.name),
            Some(&CaseOutcome::Passed),
            "{}: {}",
            case.name,
            report.render()
        );
    }
}

async fn rejects(name: &'static str, fault: Fault, why: &str) {
    let subject = Fake::new(Some(fault));
    let dir = tempfile::tempdir().unwrap();
    let report = run_suite_with(
        &subject,
        dir.path(),
        SuiteOptions::new().only(move |case| case == name),
    )
    .await
    .unwrap();
    assert!(
        matches!(report.outcome(name), Some(CaseOutcome::Failed {reason}) if reason.contains(why)),
        "{name}: {}",
        report.render()
    );
}

macro_rules! rejects_fault {
    ($test:ident, $case:literal, $fault:ident, $why:literal) => {
        #[tokio::test]
        async fn $test() {
            rejects(concat!("mid_run_model_", $case), Fault::$fault, $why).await;
        }
    };
}

rejects_fault!(
    mid_run_model_rejects_late_tool_only_event,
    "answers_on_the_next_step",
    LateEvent,
    "before the new model's tool-only response"
);
rejects_fault!(
    mid_run_model_rejects_switch_before_end,
    "answers_after_the_turn",
    SwitchBeforeEnd,
    "model requests reached"
);
rejects_fault!(
    mid_run_model_rejects_using_stale_basis,
    "old_costs_defer_until_after_the_turn",
    UseStaleBasis,
    "accepted generation and moment"
);
rejects_fault!(
    mid_run_model_rejects_using_no_basis,
    "missing_basis_defers_until_after_the_turn",
    UseNoBasis,
    "accepted generation and moment"
);
rejects_fault!(
    mid_run_model_rejects_ignoring_change_of_mind,
    "changes_mind_without_changing_the_plan",
    IgnoreChangeOfMind,
    "accepted generation and moment"
);
rejects_fault!(
    mid_run_model_rejects_resetting_moment,
    "another_refresh_keeps_the_waiting_moment",
    ResetMoment,
    "waiting model change"
);
rejects_fault!(
    mid_run_model_rejects_event_for_take_back,
    "taking_back_a_choice_keeps_the_old_model",
    EmitTakeBack,
    "emitted a model change event"
);
rejects_fault!(
    mid_run_model_rejects_leaking_the_plan,
    "old_model_never_sees_the_waiting_plan",
    LeakPlan,
    "waiting plan's tools, system text or note"
);
rejects_fault!(
    mid_run_model_rejects_reusing_old_admission,
    "refusal_explains_why_and_the_turn_continues",
    ReuseOldAdmission,
    "under a fresh admission"
);
rejects_fault!(
    mid_run_model_rejects_releasing_started_admission,
    "refusal_explains_why_and_the_turn_continues",
    ReleaseStartedAdmission,
    "ended by run_finished"
);
rejects_fault!(
    mid_run_model_rejects_leaving_run_waiting,
    "waiting_run_starts_with_the_new_model",
    KeepWaiting,
    "run did not end"
);
rejects_fault!(
    mid_run_model_rejects_ending_old_wait,
    "waiting_run_stays_waiting_if_the_change_fails",
    EndWait,
    "reported model change failure"
);
rejects_fault!(
    mid_run_model_rejects_no_changed_event_for_unknown_outcome,
    "unknown_outcome_never_retries_on_the_old_model",
    LoseChangedEvent,
    "emit model_changed"
);
rejects_fault!(
    mid_run_model_rejects_retry_of_unknown_outcome_on_old_model,
    "unknown_outcome_never_retries_on_the_old_model",
    RetryUnknown,
    "unknown outcome retried on the old model"
);
rejects_fault!(
    mid_run_model_rejects_new_admission_after_restart,
    "restart_keeps_the_durable_choice",
    RestartAdmission,
    "new admission"
);
rejects_fault!(
    mid_run_model_rejects_keeping_overtaken_admission,
    "a_newer_choice_overtakes_the_account_question",
    KeepOvertaken,
    "new account question"
);
rejects_fault!(
    mid_run_model_rejects_asking_when_free,
    "no_cost_means_no_question",
    AskForFreeChange,
    "cost-free change asked a question"
);
rejects_fault!(
    mid_run_model_rejects_ignoring_explicit_send,
    "a_send_that_named_its_model_keeps_it",
    IgnoreExplicitSend,
    "wrong current run or selection"
);
rejects_fault!(
    mid_run_model_rejects_relabelling_prior_rows,
    "each_assistant_row_names_its_own_model",
    RelabelRows,
    "their own model labels"
);

rejects_fault!(
    mid_run_model_rejects_rows_with_another_provider,
    "each_assistant_row_names_its_own_model",
    RowsWithOtherProvider,
    "their own model labels"
);

#[tokio::test]
async fn mid_run_model_rows_may_have_the_provider_before_the_model() {
    let name = "mid_run_model_each_assistant_row_names_its_own_model";
    let subject = Fake::new(Some(Fault::RowsWithProvider));
    let dir = tempfile::tempdir().unwrap();
    let report = run_suite_with(
        &subject,
        dir.path(),
        SuiteOptions::new().only(move |case| case == name),
    )
    .await
    .unwrap();
    assert_eq!(
        report.outcome(name),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn mid_run_model_undeclared_or_missing_fixture_is_named_inapplicable() {
    let name = "mid_run_model_answers_on_the_next_step";
    for declared in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut subject = Fake::new(None);
        subject.declared = declared;
        subject.has_fixture = false;
        let report = run_suite_with(
            &subject,
            dir.path(),
            SuiteOptions::new().only(move |case| case == name),
        )
        .await
        .unwrap();
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
            "{}",
            report.render()
        );
    }
}
