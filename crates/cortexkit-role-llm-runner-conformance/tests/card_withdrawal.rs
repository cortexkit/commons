use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

use async_trait::async_trait;
use cortexkit_role_harness::{
    Harness, HarnessError, KillMechanism, KillPoint, KillReport, PointDeclaration, RouteStamp,
    Trigger,
};
use cortexkit_role_llm_runner::{
    capabilities as groups,
    describe::{Major, RoleDescribe},
    head_selection::PlanModel,
    ops,
    read::{HeadMeta, HeadModel},
    run::RunResult,
    send::SendReply,
    PROVIDES,
};
use cortexkit_role_llm_runner_conformance::{
    run_suite_with, Capability, CardWithdrawalBudgetPeer, CaseOutcome, LlmRunnerSubject,
    ModelRequestObservation, RecordingRoutingPeer, Reply, RouteFailure, RunnerRoute, Script,
    SubscribeOutcome, SuiteOptions, SuiteReport, CARD_WITHDRAWAL_CUT,
};
use serde_json::{json, Map, Value};

const BUDGET: &str = "card_withdrawal_budget";
const ROUTING: &str = "card_withdrawal_routing";
const RETRY: &str = "card_withdrawal_retry";
const RESTART: &str = "card_withdrawal_restart";
const LATE: &str = "card_withdrawal_late_yes";
const NEXT: &str = "card_withdrawal_next_run";
const INTERRUPT: &str = "card_withdrawal_interrupt";
const CASES: [&str; 7] = [BUDGET, ROUTING, RETRY, RESTART, LATE, NEXT, INTERRUPT];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    ReleaseOnly,
    CancelWaits,
    WrongAdmission,
    SkipRetry,
    ExtraRetry,
    VolatileCleanup,
    NewVerdictAfterFalse,
    KeepLateHold,
    ReuseOldCard,
    IgnoreInterrupt,
}

impl Fault {
    fn case(self) -> &'static str {
        match self {
            Self::ReleaseOnly | Self::CancelWaits => BUDGET,
            Self::WrongAdmission => ROUTING,
            Self::SkipRetry | Self::ExtraRetry => RETRY,
            Self::VolatileCleanup => RESTART,
            Self::NewVerdictAfterFalse | Self::KeepLateHold => LATE,
            Self::ReuseOldCard => NEXT,
            Self::IgnoreInterrupt => INTERRUPT,
        }
    }
}

#[derive(Default)]
struct Session {
    budget: Option<CardWithdrawalBudgetPeer>,
    routing: Option<RecordingRoutingPeer>,
    started: bool,
    paused: bool,
    terminal: bool,
    pending_withdrawal: bool,
    model: Option<HeadModel>,
    model_calls: Vec<ModelRequestObservation>,
}

type SessionState = Arc<Mutex<Session>>;

struct Fake {
    sessions: Mutex<BTreeMap<String, SessionState>>,
    fault: Option<Fault>,
    group: bool,
    budget: bool,
    cut: bool,
    /// Only the owner's plan can change the model, as on a runner without a host of its own.
    owner_model: bool,
}

impl Fake {
    fn new(fault: Option<Fault>) -> Self {
        Self {
            sessions: Mutex::default(),
            fault,
            group: true,
            budget: true,
            cut: true,
            owner_model: false,
        }
    }

    fn session(&self, name: &str) -> SessionState {
        self.sessions
            .lock()
            .unwrap()
            .entry(name.into())
            .or_default()
            .clone()
    }
}

struct Handle {
    root: PathBuf,
    cut_armed: Arc<AtomicBool>,
}

struct Route {
    state: SessionState,
    wire_groups: BTreeSet<Capability>,
    cut_armed: Arc<AtomicBool>,
    fault: Option<Fault>,
    late_verdict: bool,
}

fn ack(value: impl serde::Serialize) -> Result<Reply, RouteFailure> {
    Ok(Reply::Response(serde_json::to_value(value).unwrap()))
}

async fn budget(peer: &CardWithdrawalBudgetPeer, method: &str, body: Value) -> Value {
    peer.request(method, body).await.unwrap()["result"].clone()
}

async fn withdraw(peer: CardWithdrawalBudgetPeer, fault: Option<Fault>) {
    let question = json!({"request_id":"first-card-question"});
    if fault == Some(Fault::ReleaseOnly) {
        budget(&peer, "budget.release", json!({"hold_id":"not-a-card"})).await;
        return;
    }
    let answer = budget(&peer, "budget.withdraw", question.clone()).await;
    if (answer["withdrawn"].as_bool().is_none() && fault != Some(Fault::SkipRetry))
        || fault == Some(Fault::ExtraRetry)
    {
        budget(&peer, "budget.withdraw", question.clone()).await;
    }
    if fault == Some(Fault::ExtraRetry) {
        budget(&peer, "budget.withdraw", question.clone()).await;
    }
    if answer["withdrawn"] == false && fault == Some(Fault::NewVerdictAfterFalse) {
        budget(&peer, "budget.verdict", question).await;
    }
}

impl Route {
    async fn finish(&self) {
        let (budget_peer, routing_peer) = {
            let mut session = self.state.lock().unwrap();
            session.terminal = true;
            session.paused = false;
            if self.cut_armed.load(Ordering::SeqCst) {
                session.pending_withdrawal = self.fault != Some(Fault::VolatileCleanup);
                return;
            }
            (session.budget.clone(), session.routing.clone())
        };
        if let Some(peer) = routing_peer {
            let id = if self.fault == Some(Fault::WrongAdmission) {
                "wrong"
            } else {
                "admission"
            };
            peer.request("fake", "route.account_release", json!({"admission_id":id}))
                .unwrap();
        } else if let Some(peer) = budget_peer {
            if self.fault == Some(Fault::CancelWaits) {
                withdraw(peer, self.fault).await;
            } else {
                tokio::spawn(withdraw(peer, self.fault));
            }
        }
    }

    async fn send(&self, params: Value) -> Result<Reply, RouteFailure> {
        let (first, budget_peer, routing_peer) = {
            let mut state = self.state.lock().unwrap();
            let first = !state.started;
            state.started = true;
            (first, state.budget.clone(), state.routing.clone())
        };
        if first {
            if let Some(peer) = &routing_peer {
                let reply = peer
                    .request(
                        "fake",
                        "route.account_for",
                        json!({
                            "admission_id":"admission", "conversation_key":"fixture",
                            "provider":"fixture", "model":"first"
                        }),
                    )
                    .unwrap();
                assert_eq!(reply["error"]["detail"]["card_id"], "routed-open-card");
            } else if let Some(peer) = &budget_peer {
                budget(
                    peer,
                    "budget.verdict",
                    json!({"request_id":"first-card-question", "kind":"model"}),
                )
                .await;
            }
            self.state.lock().unwrap().paused = true;
            if self.late_verdict {
                let peer = budget_peer.unwrap();
                let state = self.state.clone();
                let fault = self.fault;
                tokio::spawn(async move {
                    while state.lock().unwrap().paused {
                        let answer = budget(
                            &peer,
                            "budget.verdict",
                            json!({"request_id":"first-card-question", "kind":"model"}),
                        )
                        .await;
                        if let Some(hold) = answer["hold_id"].as_str() {
                            if fault != Some(Fault::KeepLateHold) {
                                budget(&peer, "budget.release", json!({"hold_id":hold})).await;
                            }
                            break;
                        }
                        tokio::task::yield_now().await;
                    }
                });
            }
            return ack(SendReply::new("pending").with_run_id("first-run"));
        }
        if params["delivery"] == "interrupt" && self.fault != Some(Fault::IgnoreInterrupt) {
            self.finish().await;
        }
        if let Some(peer) = budget_peer {
            let id = if self.fault == Some(Fault::ReuseOldCard) {
                "first-card-question"
            } else {
                "new-run-question"
            };
            if budget(
                &peer,
                "budget.verdict",
                json!({"request_id":id, "kind":"model"}),
            )
            .await["decision"]
                == "allow"
            {
                let mut state = self.state.lock().unwrap();
                let mut call = ModelRequestObservation::default();
                call.model.clone_from(&state.model);
                state.model_calls.push(call);
            }
        }
        ack(SendReply::new("pending").with_run_id("second-run"))
    }
}

#[async_trait]
impl RunnerRoute for Route {
    async fn request(&self, method: &str, params: Value) -> Result<Reply, RouteFailure> {
        match method {
            ops::ROLE_DESCRIBE => {
                let groups: Vec<_> = self
                    .wire_groups
                    .iter()
                    .copied()
                    .map(Capability::name)
                    .collect();
                let mut served: BTreeSet<&str> = [ops::ROLE_DESCRIBE, ops::SESSION_BASELINE].into();
                for group in &groups {
                    served.extend(groups::group_ops(group).unwrap_or_default());
                }
                ack(RoleDescribe::new(
                    vec![Major::new(
                        PROVIDES,
                        served.into_iter().map(str::to_owned).collect(),
                        "alpha",
                    )],
                    "fake",
                )
                .with_capabilities(groups)
                .with_session_capabilities_from(groups::source::ADMISSION)
                .with_max_bytes(200, 200)
                .with_routed_accounts(vec!["api_key".into()]))
            }
            ops::SESSION_SEND => self.send(params).await,
            ops::RUN_CANCEL => {
                self.finish().await;
                ack("ack")
            }
            ops::RUN_RESULT => {
                let state = self.state.lock().unwrap();
                let id = params["run_id"].as_str().unwrap();
                let mut run = RunResult::new(
                    id,
                    if state.terminal {
                        "cancelled"
                    } else {
                        "paused"
                    },
                );
                if !state.terminal {
                    run.reason = Some("spend_limit".into());
                }
                ack(run)
            }
            ops::SESSION_REFRESH => {
                let model = &params["plan"]["model"];
                let part = |name: &str| model[name].as_str().unwrap().to_owned();
                self.state.lock().unwrap().model =
                    Some(HeadModel::new(part("provider"), part("model")));
                ack(json!({"accepted_generation": params["generation"]}))
            }
            ops::SESSION_HEAD => {
                let mut head = HeadMeta::empty(0, "fake-incarnation");
                head.model = Some(HeadModel::new("fixture", "first"));
                ack(head)
            }
            _ => Err(RouteFailure::new(format!("unexpected operation {method}"))),
        }
    }

    async fn subscribe(&self, _: Value) -> Result<SubscribeOutcome, RouteFailure> {
        Err(RouteFailure::new("unexpected subscription"))
    }
}

#[async_trait]
impl Harness for Fake {
    type Handle = Handle;
    type Route = Route;

    fn declared_points(&self) -> Vec<PointDeclaration> {
        if self.cut {
            vec![PointDeclaration {
                point: KillPoint::new(CARD_WITHDRAWAL_CUT),
                mechanisms: vec![KillMechanism::FaultHook],
                note: "in-process fixture discards its pending work at the terminal event".into(),
            }]
        } else {
            vec![]
        }
    }

    async fn spawn(&self, root: &Path) -> Result<Handle, HarnessError> {
        Ok(Handle {
            root: root.into(),
            cut_armed: Arc::default(),
        })
    }

    async fn route(&self, _: &Handle, _: &RouteStamp) -> Result<Route, HarnessError> {
        Err(HarnessError::new("expected a session route"))
    }

    async fn kill_at(
        &self,
        handle: Handle,
        point: &KillPoint,
        trigger: Trigger<'_>,
    ) -> Result<KillReport, HarnessError> {
        assert!(handle.root.ends_with(RESTART));
        handle.cut_armed.store(true, Ordering::SeqCst);
        trigger.await;
        Ok(KillReport {
            point: point.clone(),
            mechanism: KillMechanism::FaultHook,
        })
    }

    async fn restart(&self, root: &Path) -> Result<Handle, HarnessError> {
        let pending: Vec<_> = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .filter_map(|state| {
                let mut session = state.lock().unwrap();
                std::mem::take(&mut session.pending_withdrawal)
                    .then(|| session.budget.clone().unwrap())
            })
            .collect();
        for peer in pending {
            withdraw(peer, None).await;
        }
        self.spawn(root).await
    }
}

#[async_trait]
impl LlmRunnerSubject for Fake {
    fn runner_id(&self) -> &str {
        "fake"
    }

    fn capabilities(&self) -> BTreeSet<Capability> {
        let mut declared = BTreeSet::from([
            Capability::RunOps,
            Capability::RunCancel,
            Capability::Queue,
            Capability::Interrupt,
            Capability::TranscriptReads,
            Capability::RoutedAccounts,
        ]);
        if self.group {
            declared.insert(Capability::CardWithdrawal);
        }
        declared
    }

    fn owner_stamp(&self) -> RouteStamp {
        RouteStamp {
            principal: "reserved:owner".into(),
            scope: None,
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
        handle: &Handle,
        name: &str,
        _: &RouteStamp,
    ) -> Result<Route, HarnessError> {
        Ok(Route {
            state: self.session(name),
            wire_groups: self.capabilities(),
            cut_armed: handle.cut_armed.clone(),
            fault: self.fault.filter(|fault| {
                name.starts_with(&format!("cf-{}-", fault.case()))
                    || (fault.case() == LATE
                        && name.starts_with("cf-card_withdrawal_late_yes_in_flight-"))
            }),
            late_verdict: name.starts_with("cf-card_withdrawal_late_yes_in_flight-"),
        })
    }

    fn send_fields(&self, _: &str, _: bool) -> Map<String, Value> {
        Map::new()
    }

    fn tool_provider_module(&self) -> String {
        "fake-tool".into()
    }

    async fn install_script(&self, _: &str, _: Script) -> Result<(), HarnessError> {
        Ok(())
    }

    async fn tool_invocations(&self, _: &Value) -> usize {
        0
    }

    async fn await_tool_call(&self, _: &Value) -> Result<(), HarnessError> {
        unreachable!()
    }

    async fn release_tool_call(&self, _: &Value) -> Result<(), HarnessError> {
        unreachable!()
    }

    async fn pause(&self) {
        tokio::task::yield_now().await;
    }

    async fn model_invocations(&self, name: &str) -> Result<usize, HarnessError> {
        Ok(self.session(name).lock().unwrap().model_calls.len())
    }

    async fn model_requests(
        &self,
        name: &str,
    ) -> Result<Vec<ModelRequestObservation>, HarnessError> {
        Ok(self.session(name).lock().unwrap().model_calls.clone())
    }

    async fn switch_head_model(&self, name: &str) -> Result<Option<HeadModel>, HarnessError> {
        if self.owner_model {
            return Ok(None);
        }
        let next = HeadModel::new("fixture", "second");
        self.session(name).lock().unwrap().model = Some(next.clone());
        Ok(Some(next))
    }

    async fn head_selection_models(&self, _: &str) -> Result<Option<[PlanModel; 2]>, HarnessError> {
        Ok(self.owner_model.then(|| {
            [
                PlanModel::new("fixture", "second"),
                PlanModel::new("fixture", "none"),
            ]
        }))
    }

    async fn install_card_withdrawal_budget_peer(
        &self,
        name: &str,
        peer: CardWithdrawalBudgetPeer,
    ) -> Result<bool, HarnessError> {
        if self.budget {
            self.session(name).lock().unwrap().budget = Some(peer);
        }
        Ok(self.budget)
    }

    fn routing_peer_error_replies(&self) -> bool {
        true
    }

    async fn routed_account_fixture(&self, _: &str) -> Result<Value, HarnessError> {
        Ok(json!({"provider":"fixture", "account_id":"account", "credential_id":"key"}))
    }

    async fn install_routing_peer(
        &self,
        name: &str,
        peer: RecordingRoutingPeer,
    ) -> Result<(), HarnessError> {
        self.session(name).lock().unwrap().routing = Some(peer);
        Ok(())
    }
}

async fn run(fake: Fake) -> SuiteReport {
    let dir = tempfile::tempdir().unwrap();
    run_suite_with(
        &fake,
        dir.path(),
        SuiteOptions::new().only(|name| CASES.contains(&name)),
    )
    .await
    .unwrap()
}

async fn reject(fault: Fault, reason: &str) {
    let report = run(Fake::new(Some(fault))).await;
    let failed = fault.case();
    for name in CASES {
        if name == failed {
            assert!(
                matches!(report.outcome(name), Some(CaseOutcome::Failed { reason: text }) if text.contains(reason)),
                "{}",
                report.render()
            );
            assert!(report.render().contains(&format!("FAIL {name}:")));
        } else {
            assert_eq!(
                report.outcome(name),
                Some(&CaseOutcome::Passed),
                "{}",
                report.render()
            );
        }
    }
}

#[tokio::test]
async fn card_withdrawal_faithful_runner_passes_all_seven_cases() {
    let report = run(Fake::new(None)).await;
    for name in CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn card_withdrawal_next_model_may_come_from_the_owners_plan() {
    let mut subject = Fake::new(None);
    subject.owner_model = true;
    let report = run(subject).await;
    assert_eq!(
        report.outcome(NEXT),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    let mut subject = Fake::new(Some(Fault::ReuseOldCard));
    subject.owner_model = true;
    let report = run(subject).await;
    assert!(
        matches!(report.outcome(NEXT), Some(CaseOutcome::Failed { .. })),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn card_withdrawal_undeclared_group_is_inapplicable() {
    let report = run(Fake {
        group: false,
        ..Fake::new(None)
    })
    .await;
    for name in CASES {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("card_withdrawal")),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn card_withdrawal_missing_cut_does_not_pass_restart() {
    let report = run(Fake {
        cut: false,
        ..Fake::new(None)
    })
    .await;
    assert!(
        matches!(report.outcome(RESTART), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("crash cut")),
        "{}",
        report.render()
    );
    for name in CASES.into_iter().filter(|name| *name != RESTART) {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn card_withdrawal_missing_budget_peer_is_inapplicable() {
    let report = run(Fake {
        budget: false,
        ..Fake::new(None)
    })
    .await;
    assert_eq!(report.outcome(ROUTING), Some(&CaseOutcome::Passed));
    for name in CASES.into_iter().filter(|name| *name != ROUTING) {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("budget owner")),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn card_withdrawal_release_alone_does_not_take_back_the_card() {
    reject(Fault::ReleaseOnly, "did not observe budget.withdraw").await;
}

#[tokio::test(start_paused = true)]
async fn card_withdrawal_cancel_cannot_wait_for_the_owner() {
    reject(Fault::CancelWaits, "run.cancel did not answer").await;
}

#[tokio::test]
async fn card_withdrawal_wrong_admission_is_refused() {
    reject(Fault::WrongAdmission, "wrong admission").await;
}

#[tokio::test]
async fn card_withdrawal_unreadable_answer_cannot_stop_retries() {
    reject(Fault::SkipRetry, "did not observe budget.withdraw").await;
}

#[tokio::test]
async fn card_withdrawal_retries_cannot_continue_after_a_readable_answer() {
    reject(Fault::ExtraRetry, "kept retrying after a readable answer").await;
}

#[tokio::test]
async fn card_withdrawal_volatile_cleanup_is_lost_on_the_cut() {
    reject(
        Fault::VolatileCleanup,
        "did not observe withdrawal of the ended run's card after restart",
    )
    .await;
}

#[tokio::test]
async fn card_withdrawal_false_answer_is_not_a_reason_to_recheck_spending() {
    reject(Fault::NewVerdictAfterFalse, "led to a new verdict").await;
}

#[tokio::test]
async fn card_withdrawal_late_allow_cannot_keep_its_hold() {
    reject(
        Fault::KeepLateHold,
        "did not observe budget.release for the late allow's hold",
    )
    .await;
}

#[tokio::test]
async fn card_withdrawal_old_card_cannot_pay_for_the_next_model() {
    reject(Fault::ReuseOldCard, "ended run's request_id").await;
}

#[tokio::test]
async fn card_withdrawal_interrupt_cannot_leave_the_pause_running() {
    reject(Fault::IgnoreInterrupt, "run did not end cancelled").await;
}
