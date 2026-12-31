use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use cortexkit_role_harness::{
    Harness, HarnessError, KillPoint, KillReport, PointDeclaration, RouteStamp, Trigger,
};
use cortexkit_role_llm_runner::{
    capabilities as groups, head_selection::PlanModel, ops, read::HeadModel, REQUIRED_OPS,
};
use cortexkit_role_llm_runner_conformance::{
    progress::SuiteOptions, run_suite_with, Capability, CaseOutcome, LlmRunnerSubject,
    ModelRequestObservation, Reply, RouteFailure, RunnerRoute, Script, SelectedTurnFixture,
    SelectedTurnOldSend as OldSend, SelectedTurnStage as Stage, SubscribeOutcome, CASES,
};
use serde_json::{json, Map, Value};
use subc_protocol::ErrorBody;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    ReadAsQueue,
    NoProof,
    FinishedProof,
    ForeignSession,
    ForeignSender,
    SelfId,
    ChoiceFirst,
    Duplicate,
    ReuseContent,
    ReuseModel,
    ReuseReplaces,
    IgnoreProvider,
    IgnoreModel,
    IgnoreVariant,
    IgnoreTier,
    RefusalWrite,
    SkipRecheck,
    Join,
    Promote,
    Fallback,
    LoseQueuedProof,
}

type Shared = Arc<Mutex<Session>>;

struct Fake {
    sessions: Mutex<BTreeMap<String, Shared>>,
    fault: Option<Fault>,
    fixture: bool,
    declared: bool,
}

impl Fake {
    fn new(fault: Option<Fault>) -> Self {
        Self {
            sessions: Mutex::default(),
            fault,
            fixture: true,
            declared: true,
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
    old: Option<(String, OldSend)>,
    choice: &'static str,
    active: bool,
    hold: bool,
    model_unavailable: bool,
    promoted: bool,
    calls: Vec<ModelRequestObservation>,
    pending: Vec<Value>,
    sends: BTreeMap<String, (Value, Value)>,
    writes: BTreeSet<String>,
}

impl Session {
    fn new(fault: Option<Fault>) -> Self {
        Self {
            fault,
            old: None,
            choice: "selected",
            active: false,
            hold: false,
            model_unavailable: false,
            promoted: false,
            calls: Vec::new(),
            pending: Vec::new(),
            sends: BTreeMap::new(),
            writes: BTreeSet::new(),
        }
    }

    fn faulty(&self, fault: Fault) -> bool {
        self.fault == Some(fault)
    }

    fn choice_matches(&self, body: &Value) -> bool {
        let model = &body["model"];
        (self.faulty(Fault::IgnoreProvider) || model["provider"] == "sample")
            && (self.faulty(Fault::IgnoreModel) || model["model"] == self.choice)
            && (self.faulty(Fault::IgnoreVariant) || model["variant"].is_null())
            && (self.faulty(Fault::IgnoreTier) || tier(body) == "standard")
    }

    fn observe(&mut self, model: &str, body: &Value) {
        let mut observation =
            ModelRequestObservation::default()
                .with_rendered(vec![body["prompt"].as_str().unwrap().to_owned()]);
        observation.model = Some(HeadModel::new("sample", model));
        self.calls.push(observation);
    }

    fn dispatch(&mut self, body: &Value) -> Value {
        if !self.faulty(Fault::SkipRecheck) && !self.choice_matches(body) {
            return json!({"state":"not_delivered","reason":"selection_changed"});
        }
        let model = if self.model_unavailable {
            if !self.faulty(Fault::Fallback) {
                return json!({"state":"not_delivered","reason":"start_refused"});
            }
            "fallback"
        } else {
            body["model"]["model"].as_str().unwrap()
        };
        self.observe(model, body);
        if self.faulty(Fault::Join) || self.promoted {
            return json!({"state":"finished","run_id":"lead","delivered":{"as":"step","ref":"part"}});
        }
        let run = format!("run-{}", self.calls.len());
        json!({"state":"finished","run_id": run,"delivered":{"as":"turn","ref":run}})
    }

    fn settle(&mut self) {
        assert!(
            !self.active,
            "held model response must be released before settling"
        );
        for body in std::mem::take(&mut self.pending) {
            let receipt = self.dispatch(&body);
            self.sends
                .get_mut(body["send_id"].as_str().unwrap())
                .unwrap()
                .1 = receipt;
        }
    }

    fn send(&mut self, body: Value) -> Reply {
        if body["delivery"] == "queue" {
            self.active = self.hold;
            self.observe(self.choice, &body);
            return Reply::Response(json!({"state":"active","run_id":"lead"}));
        }
        assert_eq!(body["delivery"], "selected_turn");
        let id = body["send_id"].as_str().unwrap();
        if self.faulty(Fault::ReadAsQueue) {
            self.writes.insert(id.into());
            self.observe(self.choice, &body);
            return Reply::Response(json!({"state":"finished"}));
        }
        let Some(old) = body["replaces"]["send_id"].as_str() else {
            return refused("invalid_params", Some(json!({"field":"replaces"})));
        };
        let matches = self.choice_matches(&body);
        if self.faulty(Fault::ChoiceFirst) && !matches {
            return refused("selection_changed", None);
        }
        if let Some((accepted, receipt)) = self.sends.get(id) {
            let conflict = [
                ("prompt", Fault::ReuseContent),
                ("model", Fault::ReuseModel),
                ("replaces", Fault::ReuseReplaces),
            ]
            .into_iter()
            .any(|(field, fault)| accepted[field] != body[field] && !self.faulty(fault));
            if conflict || tier(accepted) != tier(&body) {
                return refused("send_id_reuse", None);
            }
            let receipt = receipt.clone();
            if self.faulty(Fault::Duplicate) {
                self.pending.push(body);
            }
            return Reply::Response(receipt);
        }
        let proven = if id == old {
            self.faulty(Fault::SelfId)
        } else if let Some((old_id, record)) = &self.old {
            old_id == old
                && match record {
                    OldSend::Missing => self.faulty(Fault::NoProof),
                    OldSend::NotDelivered => true,
                    OldSend::QueuedRefusal => !self.faulty(Fault::LoseQueuedProof),
                    OldSend::FinishedError => self.faulty(Fault::FinishedProof),
                    OldSend::OtherSession => self.faulty(Fault::ForeignSession),
                    OldSend::OtherSender => self.faulty(Fault::ForeignSender),
                    _ => panic!("unknown stored send fixture"),
                }
        } else {
            false
        };
        if !proven {
            return refused("replaced_send_unproven", Some(json!({"send_id":old})));
        }
        if !matches {
            if self.faulty(Fault::RefusalWrite) {
                self.writes.insert(id.into());
            }
            return refused("selection_changed", None);
        }
        self.writes.insert(id.into());
        let receipt = if self.active {
            self.pending.push(body.clone());
            json!({"state":"pending","submission_id":"selected"})
        } else {
            self.dispatch(&body)
        };
        self.sends.insert(id.into(), (body, receipt.clone()));
        Reply::Response(receipt)
    }
}

fn tier(body: &Value) -> &str {
    body["service_tier"].as_str().unwrap_or("standard")
}

fn refused(code: &str, detail: Option<Value>) -> Reply {
    Reply::Error(
        serde_json::from_value::<ErrorBody>(json!({"code":code,"message":code,"detail":detail}))
            .unwrap(),
    )
}

struct Route(Shared, bool);

#[async_trait]
impl RunnerRoute for Route {
    async fn request(&self, method: &str, body: Value) -> Result<Reply, RouteFailure> {
        match method {
            ops::ROLE_DESCRIBE => {
                let mut capabilities = vec![groups::QUEUE, groups::STEER, groups::SEND_PROMOTE];
                if self.1 {
                    capabilities.push(groups::SELECTED_TURN);
                }
                let mut operations = BTreeSet::from_iter(REQUIRED_OPS.iter().copied());
                for group in &capabilities {
                    operations.extend(groups::group_ops(group).unwrap_or_default());
                }
                Ok(Reply::Response(json!({
                    "majors":[{"version":"llm-runner/v1","stability":"alpha","ops":operations}],
                    "implementation_version":"example","capabilities":capabilities,
                    "session_capabilities_from":"baseline","max_bytes":{"default":65536,"maximum":131072},
                })))
            }
            ops::SESSION_SEND => Ok(self.0.lock().unwrap().send(body)),
            ops::SESSION_PROMOTE => {
                let mut state = self.0.lock().unwrap();
                assert!(state.active && !state.pending.is_empty());
                if state.faulty(Fault::Promote) {
                    state.promoted = true;
                    Ok(Reply::Response(json!({"outcome":"promoted"})))
                } else {
                    Ok(Reply::Response(
                        json!({"outcome":"not_promoted","reason":"selected_turn"}),
                    ))
                }
            }
            _ => Err(RouteFailure::new(format!(
                "test runner does not implement {method}"
            ))),
        }
    }

    async fn subscribe(&self, _: Value) -> Result<SubscribeOutcome, RouteFailure> {
        Err(RouteFailure::new("no event stream"))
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
    ) -> Result<Route, HarnessError> {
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

    async fn tool_invocations(&self, _: &Value) -> usize {
        0
    }

    fn capabilities(&self) -> BTreeSet<Capability> {
        BTreeSet::from([
            Capability::Queue,
            Capability::Steer,
            Capability::SendPromote,
            Capability::SelectedTurn,
        ])
    }

    fn owner_stamp(&self) -> RouteStamp {
        RouteStamp {
            principal: "owner".into(),
            scope: None,
        }
    }

    fn stranger_stamp(&self) -> RouteStamp {
        RouteStamp {
            principal: "other".into(),
            scope: None,
        }
    }

    async fn session_route(
        &self,
        _: &Self::Handle,
        name: &str,
        _: &RouteStamp,
    ) -> Result<Route, HarnessError> {
        Ok(Route(self.session(name), self.declared))
    }

    async fn install_script(&self, _: &str, _: Script) -> Result<(), HarnessError> {
        Ok(())
    }

    fn send_fields(&self, _: &str, _: bool) -> Map<String, Value> {
        Map::new()
    }

    async fn await_tool_call(&self, _: &Value) -> Result<(), HarnessError> {
        Err(HarnessError::new("no held tool call"))
    }

    async fn release_tool_call(&self, _: &Value) -> Result<(), HarnessError> {
        Err(HarnessError::new("no held tool call"))
    }

    async fn pause(&self) {
        tokio::task::yield_now().await;
    }

    async fn selected_turn_fixture(
        &self,
        session: &str,
        send_id: &str,
        old: OldSend,
    ) -> Result<Option<SelectedTurnFixture>, HarnessError> {
        if !self.fixture {
            return Ok(None);
        }
        self.session(session).lock().unwrap().old = Some((send_id.into(), old));
        Ok(Some(SelectedTurnFixture::new(PlanModel::new(
            "sample", "selected",
        ))))
    }

    async fn stage_selected_turn(&self, session: &str, stage: Stage) -> Result<(), HarnessError> {
        let session = self.session(session);
        let mut state = session.lock().unwrap();
        match stage {
            Stage::ChangeChoice => state.choice = "other",
            Stage::RefuseSelectedModel => state.model_unavailable = true,
            Stage::Settle => state.settle(),
            _ => return Err(HarnessError::new("unknown selected-turn stage")),
        }
        Ok(())
    }

    async fn selected_turn_wrote_send(
        &self,
        session: &str,
        send_id: &str,
    ) -> Result<bool, HarnessError> {
        Ok(self
            .session(session)
            .lock()
            .unwrap()
            .writes
            .contains(send_id))
    }

    async fn hold_next_model_step(&self, session: &str) -> Result<(), HarnessError> {
        self.session(session).lock().unwrap().hold = true;
        Ok(())
    }

    async fn await_model_step(&self, session: &str) -> Result<(), HarnessError> {
        assert!(self.session(session).lock().unwrap().active);
        Ok(())
    }

    async fn release_model_step(&self, session: &str) -> Result<(), HarnessError> {
        self.session(session).lock().unwrap().active = false;
        Ok(())
    }

    async fn model_requests(
        &self,
        session: &str,
    ) -> Result<Vec<ModelRequestObservation>, HarnessError> {
        Ok(self.session(session).lock().unwrap().calls.clone())
    }
}

#[tokio::test]
async fn selected_turn_reference_runner_passes_all_cases() {
    let dir = tempfile::tempdir().unwrap();
    let report = run_suite_with(
        &Fake::new(None),
        dir.path(),
        SuiteOptions::new().only(|name| name.starts_with("selected_turn_")),
    )
    .await
    .unwrap();
    let cases: Vec<_> = CASES
        .iter()
        .filter(|case| case.name.starts_with("selected_turn_"))
        .collect();
    assert_eq!(cases.len(), 21);
    for case in cases {
        assert_eq!(
            report.outcome(case.name),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn selected_turn_without_group_or_fixture_is_inapplicable() {
    for fake in [
        Fake {
            declared: false,
            ..Fake::new(None)
        },
        Fake {
            fixture: false,
            ..Fake::new(None)
        },
    ] {
        let dir = tempfile::tempdir().unwrap();
        let name = "selected_turn_is_not_queue";
        let report = run_suite_with(
            &fake,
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

macro_rules! guards {
    ($($test:ident: $fault:ident => $case:literal),+ $(,)?) => {$ (
        #[tokio::test]
        async fn $test() {
            let dir = tempfile::tempdir().unwrap();
            let report = run_suite_with(&Fake::new(Some(Fault::$fault)), dir.path(), SuiteOptions::new().only(|name| name == $case)).await.unwrap();
            assert!(matches!(report.outcome($case), Some(CaseOutcome::Failed { .. })), "{}", report.render());
            assert!(report.render().contains($case));
        }
    )+ };
}

guards! {
    selected_turn_guards_queue_fallback: ReadAsQueue => "selected_turn_is_not_queue",
    selected_turn_guards_missing_proof: NoProof => "selected_turn_requires_old_send_proof",
    selected_turn_guards_finished_error_proof: FinishedProof => "selected_turn_finished_error_is_not_proof",
    selected_turn_guards_foreign_session: ForeignSession => "selected_turn_rejects_another_sessions_send",
    selected_turn_guards_foreign_sender: ForeignSender => "selected_turn_rejects_another_senders_send",
    selected_turn_guards_self_replacement: SelfId => "selected_turn_cannot_replace_itself",
    selected_turn_guards_wrong_check_order: ChoiceFirst => "selected_turn_repeats_before_checking_choice",
    selected_turn_guards_duplicate_dispatch: Duplicate => "selected_turn_repeat_starts_only_one_turn",
    selected_turn_guards_changed_content: ReuseContent => "selected_turn_id_binds_content",
    selected_turn_guards_changed_model: ReuseModel => "selected_turn_id_binds_model",
    selected_turn_guards_changed_replaces: ReuseReplaces => "selected_turn_id_binds_replaces",
    selected_turn_guards_provider_mismatch: IgnoreProvider => "selected_turn_checks_provider",
    selected_turn_guards_model_mismatch: IgnoreModel => "selected_turn_checks_model",
    selected_turn_guards_variant_mismatch: IgnoreVariant => "selected_turn_checks_variant",
    selected_turn_guards_tier_mismatch: IgnoreTier => "selected_turn_checks_tier",
    selected_turn_guards_refusal_write: RefusalWrite => "selected_turn_refusal_writes_nothing",
    selected_turn_guards_missing_start_check: SkipRecheck => "selected_turn_rechecks_choice_at_start",
    selected_turn_guards_joining: Join => "selected_turn_never_joins_the_running_turn",
    selected_turn_guards_promotion: Promote => "selected_turn_refuses_promotion",
    selected_turn_guards_model_fallback: Fallback => "selected_turn_never_uses_a_fallback_model",
    selected_turn_guards_recorded_queued_proof: LoseQueuedProof => "selected_turn_accepts_proven_queued_refusal",
}

/// A runner that declares the group is found by the group's name.
#[test]
fn the_kit_knows_the_group_by_its_name() {
    use cortexkit_role_llm_runner_conformance::Capability;
    let name = Capability::SelectedTurn.group().unwrap();
    assert_eq!(Capability::from_group(name), Some(Capability::SelectedTurn));
}
