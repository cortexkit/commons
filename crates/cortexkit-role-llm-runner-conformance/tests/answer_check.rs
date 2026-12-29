use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use cortexkit_role_harness::{
    Harness, HarnessError, KillMechanism, KillPoint, KillReport, PointDeclaration, RouteStamp,
    ScopeStamp, Trigger,
};
use cortexkit_role_llm_runner::{
    answer_check::{self, AnswerCheck},
    capabilities,
    describe::{Major, RoleDescribe},
    errors,
    fork_answer::{ForkAskReply, ForkFinish},
    ops,
    read::HeadMeta,
    run::{RunResult, RunStatus},
    send::SendReply,
    usage::RunUsage,
    PROVIDES,
};
use cortexkit_role_llm_runner_conformance::{
    run_suite_with, Capability, CardWithdrawalBudgetPeer, CaseOutcome, LlmRunnerSubject,
    ModelRequestObservation, ModelToolResultObservation, RawModelRequestObservation, Reply,
    RouteFailure, RunnerRoute, Script, ScriptedPart, ScriptedToolCall, ScriptedToolOutcome,
    ScriptedTurn, SubscribeOutcome, SuiteOptions, SuiteReport, ANSWER_CHECK_AFTER_END,
    ANSWER_CHECK_AFTER_FAILURE, ANSWER_CHECK_AFTER_REMINDER, SCRIPTED_TOOL,
};
use serde_json::{json, Map, Value};

const ONCE: &str = "answer_check_reminds_once";
const ANSWERED: &str = "answer_check_answered";
const FAILED_CALL: &str = "answer_check_failed_call_is_no_answer";
const LAST_REPLY: &str = "answer_check_message_during_the_last_reply";
const LATE_RESULT: &str = "answer_check_result_after_message";
const PERSON: &str = "answer_check_only_a_persons_message_counts";
const WAITING: &str = "answer_check_waiting_message_goes_first";
const BUDGET: &str = "answer_check_never_waits";
const STRUCTURED: &str = "answer_check_not_for_other_endings_structured";
const LIMIT: &str = "answer_check_not_for_other_endings_step_limit";
const CANCEL: &str = "answer_check_not_for_other_endings_cancelled";
const FORK: &str = "answer_check_not_for_other_endings_fork";
const RESTART: &str = "answer_check_restart";
const RESTART_FAILURE: &str = "answer_check_restart_after_failure";
const BYTES: &str = "answer_check_keeps_its_bytes";
const INVALID: &str = "answer_check_refuses_wrong_plans";
const UNDECLARED: &str = "answer_check_undeclared_plan_refused";
const NO_TOOL: &str = "answer_check_no_tool_no_check";
const FAILED_STEP: &str = "answer_check_extra_step_fails_before_output";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    Twice,
    EarlyFinishedEvent,
    EndedStatus,
    SenderOnReminder,
    NoHostCode,
    WrongAuthority,
    AfterSuccess,
    CountError,
    CountDenial,
    CountOldReply,
    CountLateResult,
    CountNotice,
    CountSpeaksFor,
    CountModule,
    BeatWaiting,
    FileCard,
    WaitOwner,
    AfterStructured,
    AfterLimit,
    AfterCancel,
    AfterFork,
    ForgetReminder,
    ForgetEnd,
    RetryStoredFailure,
    ChangeBytes,
    AcceptInvalid,
    WriteOnRefusal,
    AcceptUndeclared,
    MissingTool,
    FailedStepErrors,
}

struct Message {
    text: String,
    person: bool,
}

enum Phase {
    Model,
    Reply(Box<ScriptedTurn>),
    Tool(ScriptedToolCall),
    Natural,
    Spend,
    Extra,
    Failed,
}

struct Active {
    id: String,
    phase: Phase,
    newest: u64,
    seen: u64,
    answered: u64,
    waiting: Vec<Message>,
    reminders: usize,
    structured: bool,
    capped: bool,
    failures: usize,
    last: Option<Value>,
}

#[derive(Default)]
struct Session {
    root: PathBuf,
    plan: Option<Value>,
    writes: usize,
    turns: VecDeque<ScriptedTurn>,
    requests: Vec<ModelRequestObservation>,
    raw_requests: Vec<RawModelRequestObservation>,
    display: Vec<Value>,
    raw_rows: Vec<Value>,
    history: Vec<String>,
    results: BTreeMap<String, Value>,
    events: Vec<Value>,
    active: Option<Active>,
    last_run: Option<String>,
    tool_results: Vec<ModelToolResultObservation>,
    held_request: Option<usize>,
    model_held: bool,
    denied: BTreeSet<String>,
    tool_errors: BTreeSet<String>,
    invoked: Vec<Value>,
    budget: Option<CardWithdrawalBudgetPeer>,
    cut: Option<String>,
    cut_hit: bool,
}

impl Session {
    fn event(&mut self, kind: &str, run: &str, reason: Option<&str>) {
        let mut event = json!({"type":kind,"run_id":run});
        if let Some(reason) = reason {
            event["reason"] = json!(reason);
        }
        self.events.push(json!({"kind":"control","event":event}));
    }

    fn row(
        &mut self,
        run: &str,
        role: &str,
        text: &str,
        reminder: bool,
        fault: Option<Fault>,
    ) -> Value {
        let ordinal = self.display.len() + 1;
        let mid = format!("m{ordinal}");
        let mut part = json!({"type":"text", "part":"0", "text":text});
        let mut row = json!({"role":role,"text":text});
        if reminder {
            part["host"] = json!(true);
            if fault != Some(Fault::NoHostCode) {
                part["host_code"] = json!("answer_check");
            }
            if fault == Some(Fault::SenderOnReminder) {
                row["sender"] = json!("owner");
            }
        }
        row["parts"] = json!([part]);
        self.display
            .push(json!({"ordinal":ordinal,"mid":mid,"written_at":1,"row":row}));
        self.raw_rows.push(json!({"ordinal":ordinal,"mid":mid,"written_at":1,"run":{"run_id":run},"message":{"role":role,"text":text}}));
        self.history.push(text.into());
        json!({"ordinal":ordinal,"mid":mid,"text":text})
    }

    fn finish(&mut self, run: Active, state: &str) {
        let mut result = json!(RunResult::new(&run.id, state));
        if state == "completed" {
            result["final_message"] = run.last.unwrap();
        }
        if run.structured {
            result["structured_output"] =
                json!({"mode":"submit_tool","enforcement":"enforced","validation":"absent"});
        }
        self.event(
            if state == "paused" {
                "run_paused"
            } else {
                "run_finished"
            },
            &run.id,
            Some(state),
        );
        self.results.insert(run.id, result);
    }

    fn deliver(&mut self, run: &mut Active, message: Message) {
        run.newest += u64::from(message.person);
        self.row(&run.id, "user", &message.text, false, None);
    }

    fn deliver_waiting(&mut self, run: &mut Active) -> bool {
        let waiting = std::mem::take(&mut run.waiting);
        let any = !waiting.is_empty();
        for message in waiting {
            self.deliver(run, message);
        }
        any
    }

    fn model_request(&mut self, run: &Active, fork: Option<&str>, fault: Option<Fault>) {
        let mut request = ModelRequestObservation::default();
        request.tools.push(SCRIPTED_TOOL.into());
        request.rendered = self.history.clone();
        if fault == Some(Fault::ChangeBytes) && run.id != "run-1" && fork.is_none() {
            if let Some(reminder) = self
                .plan
                .as_ref()
                .and_then(|p| p["answer_check"]["text"].as_str())
            {
                if let Some(text) = request
                    .rendered
                    .iter_mut()
                    .find(|text| text.as_str() == reminder)
                {
                    *text = text.trim().to_owned();
                }
            }
        }
        request.tool_results = self.tool_results.clone();
        request.system_text = Some(
            if fault == Some(Fault::WrongAuthority) && run.reminders > 0 {
                vec![self.history.last().unwrap().clone()]
            } else {
                vec![]
            },
        );
        if run.structured {
            request.submit_result_schema = Some(json!({"type":"object"}));
        }
        self.raw_requests.push(RawModelRequestObservation::new(
            fork.map(str::to_owned),
            serde_json::to_vec(&request.rendered).unwrap(),
        ));
        self.requests.push(request);
    }

    fn eligible(&self, run: &Active, fault: Option<Fault>) -> Option<AnswerCheck> {
        let check = answer_check::plan_answer_check(self.plan.as_ref()?.as_object()?).ok()??;
        let repeats = fault == Some(Fault::Twice) && run.reminders == 1;
        (run.newest > 0
            && (run.answered != run.newest || fault == Some(Fault::AfterSuccess))
            && (run.reminders == 0 || repeats)
            && (check.tool == SCRIPTED_TOOL || fault == Some(Fault::MissingTool))
            && (!run.structured || fault == Some(Fault::AfterStructured)))
        .then_some(check)
    }

    fn reminder(&mut self, run: &mut Active, check: &AnswerCheck, fault: Option<Fault>) {
        run.reminders += 1;
        self.row(&run.id, "user", &check.text, true, fault);
        if fault == Some(Fault::EarlyFinishedEvent) {
            self.event("run_finished", &run.id, Some("completed"));
        }
        run.phase = if self.budget.is_some() {
            Phase::Spend
        } else {
            Phase::Extra
        };
    }

    fn at_cut(&mut self, point: &str) -> bool {
        if self.cut.as_deref() == Some(point) {
            self.cut_hit = true;
            true
        } else {
            false
        }
    }

    fn drive(&mut self, fault: Option<Fault>) {
        let Some(mut run) = self.active.take() else {
            return;
        };
        loop {
            match std::mem::replace(&mut run.phase, Phase::Model) {
                Phase::Spend => {
                    run.phase = Phase::Spend;
                    break;
                }
                Phase::Extra => {
                    run.phase = Phase::Extra;
                    if self.at_cut(ANSWER_CHECK_AFTER_REMINDER) {
                        break;
                    }
                    run.phase = Phase::Model;
                }
                Phase::Model => {
                    self.deliver_waiting(&mut run);
                    run.seen = run.newest;
                    self.model_request(&run, None, fault);
                    run.phase =
                        Phase::Reply(Box::new(self.turns.pop_front().unwrap_or_else(|| {
                            ScriptedTurn::new(vec![ScriptedPart::Text(
                                "Unexpected request.".into(),
                            )])
                        })));
                    if self.held_request == Some(self.requests.len()) {
                        self.held_request = None;
                        self.model_held = true;
                        break;
                    }
                }
                Phase::Reply(reply) => {
                    if reply.model_failure.is_some() {
                        run.failures += 1;
                        if run.failures >= 2 {
                            run.phase = Phase::Failed;
                        }
                        continue;
                    }
                    let mut joined = String::new();
                    let mut call = None;
                    for part in reply.parts {
                        match part {
                            ScriptedPart::Text(text) => joined.push_str(&text),
                            ScriptedPart::ToolCall(tool) => call = Some(tool),
                            _ => {}
                        }
                    }
                    run.last = Some(self.row(&run.id, "assistant", &joined, false, None));
                    if let Some(call) = call {
                        if run.capped && fault != Some(Fault::AfterLimit) {
                            self.finish(run, "max_steps");
                            return;
                        }
                        if run.capped {
                            run.phase = Phase::Natural;
                            continue;
                        }
                        if call.hold {
                            self.invoked.push(call.arguments.clone());
                        }
                        let held = call.hold;
                        run.phase = Phase::Tool(call);
                        if held {
                            break;
                        }
                    } else {
                        run.phase = Phase::Natural;
                    }
                }
                Phase::Tool(call) => {
                    let key = call.arguments.to_string();
                    let denied = self.denied.contains(&key);
                    let failed = self.tool_errors.contains(&key);
                    if !denied && !self.invoked.contains(&call.arguments) {
                        self.invoked.push(call.arguments.clone());
                    }
                    self.tool_results.push(ModelToolResultObservation::new(
                        &call.tool_call_id,
                        denied || failed,
                        None,
                        "result",
                    ));
                    if !(denied || failed)
                        || (denied && fault == Some(Fault::CountDenial))
                        || (failed && fault == Some(Fault::CountError))
                    {
                        let stale = !run.waiting.is_empty()
                            && matches!(fault, Some(Fault::CountOldReply | Fault::CountLateResult));
                        run.answered = if stale { run.newest + 1 } else { run.seen };
                    }
                }
                Phase::Natural => {
                    if self.at_cut(ANSWER_CHECK_AFTER_END) {
                        run.phase = Phase::Natural;
                        break;
                    }
                    if fault != Some(Fault::BeatWaiting) && self.deliver_waiting(&mut run) {
                        continue;
                    }
                    if let Some(check) = self.eligible(&run, fault) {
                        self.reminder(&mut run, &check, fault);
                    } else {
                        self.finish(run, "completed");
                        return;
                    }
                }
                Phase::Failed => {
                    if self.at_cut(ANSWER_CHECK_AFTER_FAILURE) {
                        run.phase = Phase::Failed;
                        break;
                    }
                    self.finish(
                        run,
                        if fault == Some(Fault::FailedStepErrors) {
                            "error"
                        } else {
                            "completed"
                        },
                    );
                    return;
                }
            }
        }
        self.active = Some(run);
    }
}

type Shared = Arc<Mutex<Session>>;

struct Fake {
    sessions: Mutex<BTreeMap<String, Shared>>,
    fault: Option<Fault>,
    declared: bool,
    fixtures: bool,
}

impl Fake {
    fn new(fault: Option<Fault>) -> Self {
        Self {
            sessions: Mutex::default(),
            fault,
            declared: true,
            fixtures: true,
        }
    }

    fn session(&self, name: &str) -> Shared {
        self.sessions
            .lock()
            .unwrap()
            .entry(name.into())
            .or_default()
            .clone()
    }
}

struct Route {
    session: Shared,
    groups: BTreeSet<Capability>,
    stamp: RouteStamp,
    fault: Option<Fault>,
}

fn ack(body: impl serde::Serialize) -> Result<Reply, RouteFailure> {
    Ok(Reply::Response(json!(body)))
}

impl Route {
    async fn spend(&self, peer: &CardWithdrawalBudgetPeer, first: bool) {
        let pressured = !first && self.fault == Some(Fault::FileCard);
        let question = json!({
            "request_id": if first { "ordinary-step" } else { "extra-step" },
            "card":if first || pressured { "offer" } else { "never" }
        });
        let result = tokio::time::timeout(
            Duration::from_millis(10),
            peer.request("budget.verdict", question),
        )
        .await;
        if first {
            return;
        }
        let mut session = self.session.lock().unwrap();
        if self.fault == Some(Fault::WaitOwner) && result.is_err() {
            return;
        }
        let run = session.active.take().unwrap();
        session.finish(run, if pressured { "paused" } else { "completed" });
    }

    async fn send(&self, params: Value) -> Result<Reply, RouteFailure> {
        let first = {
            let mut session = self.session.lock().unwrap();
            let plan = params["plan"].as_object();
            if let Some(plan) = plan {
                let declared = if self.groups.contains(&Capability::AnswerCheck) {
                    vec![capabilities::ANSWER_CHECK]
                } else {
                    vec![]
                };
                if let Err(field) = answer_check::check_plan(plan, &declared) {
                    if self.fault == Some(Fault::WriteOnRefusal) {
                        session.writes += 1;
                    }
                    if !matches!(
                        self.fault,
                        Some(Fault::AcceptInvalid | Fault::AcceptUndeclared)
                    ) {
                        return Ok(Reply::Error(serde_json::from_value(json!({
                            "code":errors::INVALID_PARAMS,"message":"bad plan","detail":{"field":field}
                        })).unwrap()));
                    }
                    return ack("accepted invalid plan");
                }
                session.plan = Some(json!(plan));
            }
            session.writes += 1;
            let sender = self.stamp.principal.strip_prefix("reserved:").unwrap();
            let marked = session
                .plan
                .as_ref()
                .and_then(|plan| plan["senders"].as_array())
                .is_some_and(|senders| {
                    senders
                        .iter()
                        .any(|entry| entry["module"] == sender && entry["person"] == true)
                });
            let notice = params["notice"] == true;
            let speaks_for = params.get("speaks_for").is_some();
            let message = Message {
                text: params["prompt"].as_str().unwrap().into(),
                person: (marked || self.fault == Some(Fault::CountModule))
                    && (!notice || self.fault == Some(Fault::CountNotice))
                    && (!speaks_for || self.fault == Some(Fault::CountSpeaksFor)),
            };
            if let Some(active) = &mut session.active {
                assert_eq!(params["delivery"], "steer");
                active.waiting.push(message);
                return ack(SendReply::new("pending").with_run_id(&active.id));
            }
            let id = format!("run-{}", session.results.len() + 1);
            let mut run = Active {
                id: id.clone(),
                phase: Phase::Model,
                newest: 0,
                seen: 0,
                answered: 0,
                waiting: vec![],
                reminders: 0,
                structured: params.get("structured_output").is_some(),
                capped: params["stop_when"]["max_steps"] == 1,
                failures: 0,
                last: None,
            };
            session.deliver(&mut run, message);
            session.event("run_started", &id, None);
            session.last_run = Some(id.clone());
            session.active = Some(run);
            (id, session.budget.clone())
        };
        let (id, peer) = first;
        if let Some(peer) = &peer {
            self.spend(peer, true).await;
        }
        let need_verdict = {
            let mut session = self.session.lock().unwrap();
            session.drive(self.fault);
            session
                .active
                .as_ref()
                .is_some_and(|run| matches!(run.phase, Phase::Spend))
        };
        if need_verdict {
            self.spend(peer.as_ref().unwrap(), false).await;
        }
        ack(SendReply::new("pending").with_run_id(id))
    }
}

#[async_trait]
impl RunnerRoute for Route {
    async fn request(&self, method: &str, params: Value) -> Result<Reply, RouteFailure> {
        if method == ops::SESSION_SEND {
            return self.send(params).await;
        }
        let mut session = self.session.lock().unwrap();
        match method {
            ops::ROLE_DESCRIBE => {
                let groups: Vec<_> = self
                    .groups
                    .iter()
                    .filter_map(|c| c.group().map(str::to_owned))
                    .chain(std::iter::once(capabilities::CALL_YIELD.to_owned()))
                    .collect();
                let mut served: BTreeSet<_> = [ops::ROLE_DESCRIBE, ops::SESSION_BASELINE].into();
                for group in &groups {
                    served.extend(capabilities::group_ops(group).unwrap_or_default());
                }
                let mut describe = json!(RoleDescribe::new(
                    vec![Major::new(
                        PROVIDES,
                        served.into_iter().map(str::to_owned).collect(),
                        "alpha"
                    )],
                    "fake"
                )
                .with_capabilities(groups)
                .with_session_capabilities_from(capabilities::source::ADMISSION)
                .with_max_bytes(200, 200));
                describe["fork_idle_s"] = json!(30);
                ack(describe)
            }
            ops::RUN_RESULT => {
                let id = params["run_id"].as_str().unwrap();
                ack(session
                    .results
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| json!(RunResult::new(id, "active"))))
            }
            ops::RUN_STATUS => {
                let id = params["run_id"].as_str().unwrap();
                let state = if self.fault == Some(Fault::EndedStatus) {
                    "completed"
                } else {
                    session
                        .results
                        .get(id)
                        .and_then(|r| r["state"].as_str())
                        .unwrap_or("active")
                };
                ack(RunStatus::new(state))
            }
            ops::RUN_CANCEL => {
                let mut run = session.active.take().unwrap();
                if self.fault == Some(Fault::AfterCancel) {
                    run.phase = Phase::Natural;
                    session.active = Some(run);
                } else {
                    session.finish(run, "cancelled");
                }
                ack("ack")
            }
            ops::SESSION_HISTORY => ack(json!({"incarnation":"fixture","history_version":0,
                "messages": if params["form"] == "display" { &session.display } else { &session.raw_rows }})),
            ops::SESSION_HEAD => ack(HeadMeta::empty(0, "fixture")),
            ops::SESSION_FORK_PREPARE => ack(json!({"fork_id":"fork"})),
            ops::SESSION_FORK_ASK => {
                let mut fork = Active {
                    id: "fork".into(),
                    phase: Phase::Model,
                    newest: 1,
                    seen: 1,
                    answered: 0,
                    waiting: vec![],
                    reminders: 0,
                    structured: false,
                    capped: false,
                    failures: 0,
                    last: None,
                };
                session.model_request(&fork, Some("fork"), None);
                let answer = match &session.turns.pop_front().unwrap().parts[0] {
                    ScriptedPart::Text(text) => text.clone(),
                    _ => panic!("expected a scripted fork answer"),
                };
                if self.fault == Some(Fault::AfterFork) {
                    let check = session.eligible(&fork, None).unwrap();
                    session.reminder(&mut fork, &check, None);
                    session.model_request(&fork, Some("fork"), None);
                }
                ack(ForkAskReply::new(
                    answer,
                    ForkFinish::EndTurn,
                    RunUsage::default(),
                ))
            }
            _ => Err(RouteFailure::new(format!("unexpected operation {method}"))),
        }
    }

    async fn subscribe(&self, _: Value) -> Result<SubscribeOutcome, RouteFailure> {
        Ok(SubscribeOutcome::Events(
            self.session.lock().unwrap().events.clone(),
        ))
    }
}

const CUTS: &[&str] = &[
    ANSWER_CHECK_AFTER_END,
    ANSWER_CHECK_AFTER_REMINDER,
    ANSWER_CHECK_AFTER_FAILURE,
];

#[async_trait]
impl Harness for Fake {
    type Handle = PathBuf;
    type Route = Route;

    fn declared_points(&self) -> Vec<PointDeclaration> {
        CUTS.iter()
            .filter(|_| self.fixtures)
            .map(|name| PointDeclaration {
                point: KillPoint::new(*name),
                mechanisms: vec![KillMechanism::FaultHook],
                note: "stop at a durable transition before driving the next phase".into(),
            })
            .collect()
    }

    async fn spawn(&self, root: &Path) -> Result<Self::Handle, HarnessError> {
        Ok(root.into())
    }

    async fn route(&self, _: &Self::Handle, _: &RouteStamp) -> Result<Route, HarnessError> {
        Err(HarnessError::new("expected a session route"))
    }

    async fn kill_at(
        &self,
        root: PathBuf,
        point: &KillPoint,
        trigger: Trigger<'_>,
    ) -> Result<KillReport, HarnessError> {
        let sessions: Vec<_> = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .filter(|session| {
                let session = session.lock().unwrap();
                session.root == root && session.active.is_some()
            })
            .cloned()
            .collect();
        let [session] = sessions.as_slice() else {
            return Err(HarnessError::new("no single live session to cut"));
        };
        let name = CUTS
            .iter()
            .find(|name| KillPoint::new(**name) == *point)
            .unwrap();
        session.lock().unwrap().cut = Some((*name).into());
        trigger.await;
        if !session.lock().unwrap().cut_hit {
            return Err(HarnessError::new("trigger did not reach the cut"));
        }
        Ok(KillReport {
            point: point.clone(),
            mechanism: KillMechanism::FaultHook,
        })
    }

    async fn restart(&self, root: &Path) -> Result<Self::Handle, HarnessError> {
        for session in self.sessions.lock().unwrap().values() {
            let mut session = session.lock().unwrap();
            if session.root != root || !session.cut_hit {
                continue;
            }
            let cut = session.cut.take();
            session.cut_hit = false;
            let mut run = session.active.take().unwrap();
            match (self.fault, cut.as_deref()) {
                (Some(Fault::ForgetReminder), Some(ANSWER_CHECK_AFTER_REMINDER)) => {
                    run.reminders = 0;
                    run.phase = Phase::Natural;
                }
                (Some(Fault::ForgetEnd), Some(ANSWER_CHECK_AFTER_END)) => {
                    session.finish(run, "completed");
                    continue;
                }
                (Some(Fault::RetryStoredFailure), Some(ANSWER_CHECK_AFTER_FAILURE)) => {
                    run.phase = Phase::Extra
                }
                _ => {}
            }
            session.active = Some(run);
            session.drive(self.fault);
        }
        Ok(root.into())
    }
}

#[async_trait]
impl LlmRunnerSubject for Fake {
    fn runner_id(&self) -> &str {
        "answer-check-fixture"
    }

    fn capabilities(&self) -> BTreeSet<Capability> {
        let mut caps = BTreeSet::from([
            Capability::Plans,
            Capability::Queue,
            Capability::Steer,
            Capability::TranscriptReads,
            Capability::RunOps,
            Capability::RunStatus,
            Capability::RunCancel,
            Capability::DeliveryOrder,
            Capability::HistoryDisplay,
            Capability::HostHistory,
            Capability::ReadDisplayFacts,
            Capability::Streaming,
            Capability::LiveEvents,
            Capability::MessageMarks,
            Capability::Notices,
            Capability::RenderedModelInput,
            Capability::HoldToolCalls,
            Capability::ForkAnswer,
            Capability::MaxSteps,
            Capability::StructuredOutput,
        ]);
        if self.declared {
            caps.insert(Capability::AnswerCheck);
        }
        caps
    }

    fn owner_stamp(&self) -> RouteStamp {
        RouteStamp {
            principal: "reserved:owner".into(),
            scope: Some(ScopeStamp {
                owner: "reserved:owner".into(),
                scope_ref: "fixture".into(),
                scope_epoch: 1,
            }),
        }
    }

    fn stranger_stamp(&self) -> RouteStamp {
        RouteStamp {
            principal: "reserved:stranger".into(),
            scope: None,
        }
    }

    async fn session_route(
        &self,
        root: &Self::Handle,
        name: &str,
        stamp: &RouteStamp,
    ) -> Result<Route, HarnessError> {
        let session = self.session(name);
        session.lock().unwrap().root = root.clone();
        Ok(Route {
            session,
            groups: self.capabilities(),
            stamp: stamp.clone(),
            fault: self.fault,
        })
    }

    fn send_fields(&self, _: &str, _: bool) -> Map<String, Value> {
        Map::new()
    }

    fn send_fields_with_plan(
        &self,
        _: &str,
        _: bool,
        members: &Map<String, Value>,
    ) -> Option<Map<String, Value>> {
        Some(Map::from_iter([("plan".into(), json!(members))]))
    }

    fn tool_provider_module(&self) -> String {
        "fake-tool".into()
    }

    async fn install_script(&self, name: &str, script: Script) -> Result<(), HarnessError> {
        self.session(name).lock().unwrap().turns = script.turns.into();
        Ok(())
    }

    async fn tool_invocations(&self, arguments: &Value) -> usize {
        self.sessions
            .lock()
            .unwrap()
            .values()
            .map(|session| {
                session
                    .lock()
                    .unwrap()
                    .invoked
                    .iter()
                    .filter(|value| *value == arguments)
                    .count()
            })
            .sum()
    }

    async fn await_tool_call(&self, arguments: &Value) -> Result<(), HarnessError> {
        if self.tool_invocations(arguments).await == 1 {
            Ok(())
        } else {
            Err(HarnessError::new("held tool call was not dispatched"))
        }
    }

    async fn release_tool_call(&self, arguments: &Value) -> Result<(), HarnessError> {
        for session in self.sessions.lock().unwrap().values() {
            let mut session = session.lock().unwrap();
            if let Some(Active {
                phase: Phase::Tool(call),
                ..
            }) = &mut session.active
            {
                if &call.arguments == arguments {
                    call.hold = false;
                    session.drive(self.fault);
                    return Ok(());
                }
            }
        }
        Err(HarnessError::new("no held tool call to release"))
    }

    async fn set_scripted_tool_outcome(
        &self,
        name: &str,
        args: &Value,
        _: ScriptedToolOutcome,
    ) -> Result<(), HarnessError> {
        self.session(name)
            .lock()
            .unwrap()
            .tool_errors
            .insert(args.to_string());
        Ok(())
    }

    async fn deny_tool_call(&self, name: &str, args: &Value) -> Result<bool, HarnessError> {
        self.session(name)
            .lock()
            .unwrap()
            .denied
            .insert(args.to_string());
        Ok(true)
    }

    async fn hold_next_model_step(&self, name: &str) -> Result<(), HarnessError> {
        let session = self.session(name);
        let mut session = session.lock().unwrap();
        session.held_request = Some(session.requests.len() + 1);
        Ok(())
    }

    async fn hold_model_request(&self, name: &str, ordinal: usize) -> Result<bool, HarnessError> {
        if self.fixtures {
            self.session(name).lock().unwrap().held_request = Some(ordinal);
        }
        Ok(self.fixtures)
    }

    async fn await_model_step(&self, name: &str) -> Result<(), HarnessError> {
        if self.session(name).lock().unwrap().model_held {
            Ok(())
        } else {
            Err(HarnessError::new("extra model request was never held"))
        }
    }

    async fn release_model_step(&self, name: &str) -> Result<(), HarnessError> {
        let session = self.session(name);
        let mut session = session.lock().unwrap();
        session.model_held = false;
        session.drive(self.fault);
        Ok(())
    }

    async fn model_requests(
        &self,
        name: &str,
    ) -> Result<Vec<ModelRequestObservation>, HarnessError> {
        Ok(self.session(name).lock().unwrap().requests.clone())
    }

    async fn raw_model_requests(
        &self,
        name: &str,
    ) -> Result<Vec<RawModelRequestObservation>, HarnessError> {
        Ok(self.session(name).lock().unwrap().raw_requests.clone())
    }

    fn answer_check_system_after_reply(&self, _: &str) -> Option<bool> {
        Some(false)
    }

    fn supports_model_failure_fixture(&self) -> bool {
        true
    }

    async fn call_yield_admission_state(
        &self,
        name: &str,
    ) -> Result<Option<Vec<u8>>, HarnessError> {
        let session = self.session(name);
        let session = session.lock().unwrap();
        Ok(self.fixtures.then(|| session.writes.to_le_bytes().to_vec()))
    }

    async fn install_card_withdrawal_budget_peer(
        &self,
        name: &str,
        peer: CardWithdrawalBudgetPeer,
    ) -> Result<bool, HarnessError> {
        if self.fixtures {
            self.session(name).lock().unwrap().budget = Some(peer);
        }
        Ok(self.fixtures)
    }

    async fn pause(&self) {
        tokio::task::yield_now().await;
    }
}

async fn run(fake: Fake, filter: impl Fn(&str) -> bool + Send + Sync + 'static) -> SuiteReport {
    let dir = tempfile::tempdir().unwrap();
    run_suite_with(&fake, dir.path(), SuiteOptions::new().only(filter))
        .await
        .unwrap()
}

#[tokio::test]
async fn answer_check_faithful_runner_passes_every_applicable_case() {
    let report = run(Fake::new(None), |name| name.starts_with("answer_check_")).await;
    for spec in cortexkit_role_llm_runner_conformance::CASES
        .iter()
        .filter(|spec| spec.name.starts_with("answer_check_"))
    {
        if spec.name == UNDECLARED {
            assert!(matches!(
                report.outcome(spec.name),
                Some(CaseOutcome::Inapplicable { .. })
            ));
        } else {
            assert_eq!(
                report.outcome(spec.name),
                Some(&CaseOutcome::Passed),
                "{}",
                report.render()
            );
        }
    }
    let mut fake = Fake::new(None);
    fake.declared = false;
    let report = run(fake, |name| name.starts_with("answer_check_")).await;
    assert_eq!(
        report.outcome(UNDECLARED),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    assert!(
        matches!(report.outcome(ONCE), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("answer_check"))
    );
}

#[tokio::test]
async fn answer_check_missing_fixtures_are_inapplicable_by_name() {
    let mut fake = Fake::new(None);
    fake.fixtures = false;
    let cases = [ONCE, BUDGET, RESTART, RESTART_FAILURE, INVALID];
    let report = run(fake, move |name| cases.contains(&name)).await;
    for (name, fixture) in [
        (ONCE, "hold"),
        (BUDGET, "spending owner"),
        (RESTART, "crash cut"),
        (RESTART_FAILURE, "crash cut"),
        (INVALID, "admission-state snapshot"),
    ] {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason.contains(fixture)),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn answer_check_faults_are_rejected_by_the_named_rule() {
    use Fault::*;
    for (fault, case, reason) in [
        (Twice, ONCE, "model requests"),
        (
            EarlyFinishedEvent,
            ONCE,
            "run_started/run_finished ordering",
        ),
        (EndedStatus, ONCE, "run.status exposed an ended state"),
        (SenderOnReminder, ONCE, "stored reminder has a sender"),
        (NoHostCode, ONCE, "host_code"),
        (WrongAuthority, ONCE, "wrong authority"),
        (AfterSuccess, ANSWERED, "successful answer tool call"),
        (CountError, FAILED_CALL, "failed answer tool call"),
        (CountDenial, FAILED_CALL, "denied answer tool call"),
        (CountOldReply, LAST_REPLY, "reply already being written"),
        (
            CountLateResult,
            LATE_RESULT,
            "result arrived after the person joined",
        ),
        (CountModule, PERSON, "unmarked sender"),
        (CountNotice, PERSON, "notice must not count"),
        (CountSpeaksFor, PERSON, "speaks_for must not count"),
        (BeatWaiting, WAITING, "waiting steer must join first"),
        (FileCard, BUDGET, "card: never"),
        (WaitOwner, BUDGET, "did not end completed"),
        (AfterStructured, STRUCTURED, "model requests"),
        (AfterLimit, LIMIT, "max_steps"),
        (AfterCancel, CANCEL, "cancelled"),
        (AfterFork, FORK, "side question"),
        (ForgetEnd, RESTART, "last assistant reply"),
        (ForgetReminder, RESTART, "unchanged copy"),
        (
            RetryStoredFailure,
            RESTART_FAILURE,
            "retried the extra request",
        ),
        (ChangeBytes, BYTES, "unchanged copy"),
        (AcceptInvalid, INVALID, "null member"),
        (WriteOnRefusal, INVALID, "wrote admission state"),
        (AcceptUndeclared, UNDECLARED, "undeclared runner"),
        (MissingTool, NO_TOOL, "model requests"),
        (FailedStepErrors, FAILED_STEP, "end completed"),
    ] {
        let mut fake = Fake::new(Some(fault));
        fake.declared = case != UNDECLARED;
        let report = run(fake, move |name| name == case).await;
        assert!(
            matches!(report.outcome(case), Some(CaseOutcome::Failed { reason: text }) if text.contains(reason)),
            "expected {case} to fail mentioning {reason:?}: {}",
            report.render()
        );
        assert!(report.render().contains(&format!("FAIL {case}:")));
    }
}
