use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use cortexkit_role_harness::{
    Harness, HarnessError, KillPoint, KillReport, PointDeclaration, RouteStamp, Trigger,
};
use cortexkit_role_llm_runner::{
    capabilities,
    describe::{Major, RoleDescribe},
    PROVIDES, REQUIRED_OPS,
};
use serde_json::Map;

use crate::{
    route::{RouteFailure, SubscribeOutcome},
    run_suite_with,
    subject::Capability,
    CaseOutcome, SuiteOptions,
};

#[derive(Clone, Default)]
struct Fake {
    fault: &'static str,
    sessions: Arc<Mutex<BTreeMap<String, Record>>>,
}

#[derive(Default)]
struct Record {
    peer: Option<RecordingRoutingPeer>,
    model_held: bool,
    requests: usize,
    queued: Option<String>,
    refusal_detail: Option<Value>,
    terminal_provider_reset: Option<u64>,
    first_snapshot: Option<Value>,
    error: Option<Value>,
    wait: Option<Value>,
    run_wait: bool,
}

struct Route {
    fake: Fake,
    session: String,
}

fn capabilities() -> BTreeSet<Capability> {
    BTreeSet::from([
        Capability::RoutedAccounts,
        Capability::Queue,
        Capability::RunOps,
        Capability::RunStatus,
        Capability::SendStatus,
        Capability::TranscriptReads,
        Capability::WaitForAccount,
    ])
}

fn describe() -> Value {
    let ops = REQUIRED_OPS
        .iter()
        .copied()
        .chain([
            ops::SESSION_SEND,
            ops::SESSION_HEAD,
            ops::SESSION_READ,
            ops::RUN_RESULT,
            ops::RUN_STATUS,
            ops::SESSION_SEND_STATUS,
            ops::SEND_STATUS,
        ])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let groups = [
        capabilities::ROUTED_ACCOUNTS,
        capabilities::QUEUE,
        capabilities::RUN_OPS,
        capabilities::RUN_STATUS,
        capabilities::SEND_STATUS,
        capabilities::TRANSCRIPT_READS,
        capabilities::WAIT_FOR_ACCOUNT,
        capabilities::RUN_AWAITS,
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    serde_json::to_value(
        RoleDescribe::new(vec![Major::new(PROVIDES, ops, "alpha")], "fake")
            .with_capabilities(groups)
            .with_routed_accounts(vec!["oauth".into()])
            .with_max_bytes(16_384, 32_768)
            .with_session_capabilities_from("baseline"),
    )
    .unwrap()
}

fn refusal_detail(peer: &RecordingRoutingPeer, id: &str) -> Value {
    let reply = peer.request("fake", "route.account_for", json!({
        "provider":"fake-provider", "model":"small", "conversation_key":"fixture", "admission_id":id
    })).unwrap();
    assert_eq!(reply["error"]["code"], "account_pool_exhausted");
    reply["error"]["detail"].clone()
}

fn valid_snapshot(detail: &Value) -> Option<Value> {
    let snapshot = detail.get("pool_reset")?;
    (snapshot["accounts"].as_u64().is_some_and(|n| n > 0)
        && (snapshot.get("resets_at_ms").is_none() && snapshot.get("limit_window").is_none()
            || snapshot["resets_at_ms"].is_u64() && snapshot["limit_window"].is_string()))
    .then(|| snapshot.clone())
}

fn attach(record: &mut Value, display: Option<Value>) {
    if let Some(display) = display {
        record["pool_reset"] = display;
    }
}

fn run_failure(record: &mut Record, detail: &Value, fault: &str) {
    let mut error = json!({"provider_code":LIMIT,"class":"transient","message":"limited"});
    if let Some(reset) = record.terminal_provider_reset {
        error["resets_at_ms"] = json!(reset);
    }
    let display = valid_snapshot(detail).map(|mut snapshot| {
        if fault == "changes" {
            snapshot["accounts"] = json!(9);
        }
        snapshot
    });
    attach(&mut error, display);
    record.error = Some(error);
}

fn immediate_reply(record: &mut Record, detail: &Value, fault: &str) -> Reply {
    if fault == "rejects_malformed"
        && detail.get("pool_reset").is_some()
        && valid_snapshot(detail).is_none()
    {
        return Reply::Error(
            serde_json::from_value(
                json!({"code":"invalid_request","message":"invalid pool_reset"}),
            )
            .unwrap(),
        );
    }
    let seconds = detail["reset_at_ms"]
        .as_u64()
        .unwrap()
        .saturating_sub(now_ms())
        / 1_000;
    let mut out = json!({"routing_code":"account_pool_exhausted","class":"transient","retry_after_s":seconds,"retry_after_secs":seconds as f64});
    let mut display = valid_snapshot(detail);
    if let Some(value) = &display {
        record.first_snapshot = Some(value.clone());
    }
    match fault {
        "drops" => display = None,
        "keeps_stale" if display.is_none() => display = record.first_snapshot.clone(),
        "invents" if display.is_none() => display = Some(json!({"accounts":1})),
        _ => {}
    }
    attach(&mut out, display);
    Reply::Error(
        serde_json::from_value(json!({"code":LIMIT,"message":"limited","detail":out})).unwrap(),
    )
}

#[async_trait]
impl RunnerRoute for Route {
    async fn request(&self, method: &str, params: Value) -> Result<Reply, RouteFailure> {
        if method == ops::ROLE_DESCRIBE {
            return Ok(Reply::Response(describe()));
        }
        let fault = self.fake.fault;
        let mut world = self.fake.sessions.lock().unwrap();
        let record = world.entry(self.session.clone()).or_default();
        let run = "test-run";
        match method {
            ops::SESSION_SEND => {
                let id = params["send_id"].as_str().unwrap();
                if record.model_held {
                    if record.requests == 0 {
                        record.requests += 1;
                        return Ok(Reply::Response(
                            json!({"state":"active","submission_id":id,"run_id":"opening"}),
                        ));
                    }
                    record.queued = Some(id.into());
                    return Ok(Reply::Response(
                        json!({"state":"pending","submission_id":id}),
                    ));
                }
                if let Some(detail) = record.refusal_detail.take() {
                    record.requests += 1;
                    run_failure(record, &detail, fault);
                    return Ok(Reply::Response(
                        json!({"state":"active","submission_id":id,"run_id":run}),
                    ));
                }
                let peer = record.peer.as_ref().unwrap();
                if self.session.contains("pool_reset_continuation_hold") {
                    let hold = peer
                        .request("fake", "route.account_for", json!({"mode":"continue"}))
                        .unwrap();
                    if fault.starts_with("ends_at_hold") {
                        let recheck = hold["result"]["until_ms"].as_u64().unwrap();
                        record.terminal_provider_reset = Some(recheck + 600_000);
                        let mut detail = hold["result"].clone();
                        if fault == "ends_at_hold_without_snapshot" {
                            detail.as_object_mut().unwrap().remove("pool_reset");
                        }
                        run_failure(record, &detail, fault);
                        return Ok(Reply::Response(
                            json!({"state":"active","submission_id":id,"run_id":run}),
                        ));
                    }
                    let mut wait = json!({"party":"runner","reason":"account_limit","since_ms":now_ms(),"next_ms":hold["result"]["until_ms"]});
                    if fault != "loses_hold" {
                        attach(&mut wait, valid_snapshot(&hold["result"]));
                    }
                    record.wait = Some(wait);
                    record.run_wait = true;
                    return Ok(Reply::Response(
                        json!({"state":"active","submission_id":id,"run_id":run}),
                    ));
                }
                let detail = refusal_detail(peer, id);
                if params["wait_for_account"] == true {
                    let mut wait = json!({"party":"runner","reason":"account_limit","since_ms":now_ms(),"next_ms":detail["reset_at_ms"]});
                    attach(&mut wait, valid_snapshot(&detail));
                    if fault == "uses_display_time" {
                        wait["next_ms"] = wait["pool_reset"]["resets_at_ms"].clone();
                    }
                    if fault == "retries_early" {
                        let at = wait["pool_reset"]["resets_at_ms"].as_u64().unwrap();
                        let peer = peer.clone();
                        let id = id.to_owned();
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(at.saturating_sub(now_ms())))
                                .await;
                            refusal_detail(&peer, &id);
                        });
                    }
                    record.wait = Some(wait.clone());
                    return Ok(Reply::Response(
                        json!({"state":"pending","submission_id":id,"send_awaits":wait}),
                    ));
                }
                Ok(immediate_reply(record, &detail, fault))
            }
            ops::SESSION_SEND_STATUS => {
                let id = &params["send_id"];
                let reply = if let Some(wait) = &record.wait {
                    let mut wait = wait.clone();
                    if fault == "drops_waiting_send" {
                        wait.as_object_mut().unwrap().remove("pool_reset");
                    }
                    json!({"state":"pending","submission_id":id,"send_awaits":wait})
                } else {
                    match fault {
                        "routing_names_its_refusal" => {
                            json!({"state":"not_delivered","submission_id":id,"run_id":run,"reason":"routing_refused"})
                        }
                        "routing_names_no_run" => {
                            json!({"state":"not_delivered","submission_id":id,"reason":"routing_refused"})
                        }
                        "start_names_no_run" => {
                            json!({"state":"not_delivered","submission_id":id,"reason":"start_refused"})
                        }
                        _ => {
                            json!({"state":"not_delivered","submission_id":id,"run_id":run,"reason":"start_refused"})
                        }
                    }
                };
                Ok(Reply::Response(reply))
            }
            ops::RUN_RESULT | ops::RUN_STATUS if record.run_wait => {
                let wait = record.wait.as_ref().unwrap();
                Ok(Reply::Response(
                    json!({"run_id":run,"state":"paused","awaits":wait,"resume_not_before_ms":wait["next_ms"]}),
                ))
            }
            ops::RUN_STATUS if fault != "names_another_run" => Ok(Reply::Response(
                json!({"state":"error","error":record.error}),
            )),
            ops::RUN_STATUS => Ok(Reply::Response(
                json!({"run_id":"another-run","state":"error","error":record.error}),
            )),
            ops::RUN_RESULT => Ok(Reply::Response(
                json!({"run_id":run,"state":"error","error":record.error}),
            )),
            ops::SESSION_HEAD if record.run_wait => Ok(Reply::Response(
                json!({"last_run_state":{"run_id":run,"state":"paused","awaits":record.wait}}),
            )),
            ops::SESSION_HEAD if record.wait.is_some() => Ok(Reply::Response(
                json!({"waiting_send":{"awaits":record.wait}}),
            )),
            ops::SESSION_HEAD if fault == "head_keeps_the_earlier_run" => Ok(Reply::Response(
                json!({"last_run_state":{"run_id":"earlier-run","state":"completed"}}),
            )),
            ops::SESSION_HEAD if fault == "earlier_run_takes_the_error" => Ok(Reply::Response(
                json!({"last_run_state":{"run_id":"earlier-run","state":"error"},"last_run_error":record.error}),
            )),
            ops::SESSION_HEAD => Ok(Reply::Response(
                json!({"last_run_state":{"run_id":run,"state":"error"},"last_run_error":record.error}),
            )),
            _ => Err(RouteFailure::new(method)),
        }
    }

    async fn subscribe(&self, _: Value) -> Result<SubscribeOutcome, RouteFailure> {
        Err(RouteFailure::new("no subscription in the fixture"))
    }
}

#[async_trait]
impl Harness for Fake {
    type Handle = ();
    type Route = Route;

    fn declared_points(&self) -> Vec<PointDeclaration> {
        vec![]
    }
    async fn spawn(&self, _: &Path) -> Result<(), HarnessError> {
        Ok(())
    }
    async fn route(&self, _: &(), stamp: &RouteStamp) -> Result<Route, HarnessError> {
        self.session_route(&(), "", stamp).await
    }
    async fn kill_at(
        &self,
        _: (),
        _: &KillPoint,
        _: Trigger<'_>,
    ) -> Result<KillReport, HarnessError> {
        Err(HarnessError::new("no kill points in the fixture"))
    }
    async fn restart(&self, _: &Path) -> Result<(), HarnessError> {
        if self.fault == "loses_on_restart" {
            for record in self.sessions.lock().unwrap().values_mut() {
                if let Some(error) = record.error.as_mut().and_then(Value::as_object_mut) {
                    error.remove("pool_reset");
                }
            }
        }
        Ok(())
    }
}

#[async_trait]
impl LlmRunnerSubject for Fake {
    fn runner_id(&self) -> &str {
        "fake-runner"
    }
    fn capabilities(&self) -> BTreeSet<Capability> {
        capabilities()
    }
    fn owner_stamp(&self) -> RouteStamp {
        RouteStamp {
            principal: "owner".into(),
            scope: None,
        }
    }
    fn stranger_stamp(&self) -> RouteStamp {
        RouteStamp {
            principal: "stranger".into(),
            scope: None,
        }
    }
    async fn session_route(
        &self,
        _: &(),
        session: &str,
        _: &RouteStamp,
    ) -> Result<Route, HarnessError> {
        Ok(Route {
            fake: self.clone(),
            session: session.into(),
        })
    }
    fn send_fields(&self, _: &str, _: bool) -> Map<String, Value> {
        Map::new()
    }
    fn tool_provider_module(&self) -> String {
        "fake-tools".into()
    }
    async fn install_script(&self, _: &str, _: Script) -> Result<(), HarnessError> {
        Ok(())
    }
    async fn tool_invocations(&self, _: &Value) -> usize {
        0
    }
    async fn await_tool_call(&self, _: &Value) -> Result<(), HarnessError> {
        Err(HarnessError::new("no tools"))
    }
    async fn release_tool_call(&self, _: &Value) -> Result<(), HarnessError> {
        Err(HarnessError::new("no tools"))
    }
    async fn pause(&self) {
        tokio::task::yield_now().await;
    }
    async fn model_invocations(&self, session: &str) -> Result<usize, HarnessError> {
        Ok(self.sessions.lock().unwrap()[session].requests)
    }
    fn supports_model_failure_fixture(&self) -> bool {
        true
    }
    fn routing_peer_error_replies(&self) -> bool {
        true
    }
    async fn routed_account_fixture(&self, _: &str) -> Result<Value, HarnessError> {
        Ok(
            json!({"provider":"fake-provider","account_id":"fake-account","credential_id":"fake-credential"}),
        )
    }
    async fn install_routing_peer(
        &self,
        session: &str,
        peer: RecordingRoutingPeer,
    ) -> Result<(), HarnessError> {
        self.sessions
            .lock()
            .unwrap()
            .entry(session.into())
            .or_default()
            .peer = Some(peer);
        Ok(())
    }
    async fn prepare_terminal_pool_reset(
        &self,
        session: &str,
        detail: &Value,
        reset: u64,
    ) -> Result<bool, HarnessError> {
        let mut world = self.sessions.lock().unwrap();
        let record = world.entry(session.into()).or_default();
        record.refusal_detail = Some(detail.clone());
        record.terminal_provider_reset = Some(reset);
        Ok(true)
    }
    async fn hold_next_model_step(&self, session: &str) -> Result<(), HarnessError> {
        self.sessions
            .lock()
            .unwrap()
            .entry(session.into())
            .or_default()
            .model_held = true;
        Ok(())
    }
    async fn await_model_step(&self, session: &str) -> Result<(), HarnessError> {
        if self.sessions.lock().unwrap()[session].requests == 1 {
            Ok(())
        } else {
            Err(HarnessError::new("first model request was not made"))
        }
    }
    async fn release_model_step(&self, session: &str) -> Result<(), HarnessError> {
        let mut world = self.sessions.lock().unwrap();
        let record = world.get_mut(session).unwrap();
        record.model_held = false;
        if let Some(id) = record.queued.as_deref() {
            let detail = refusal_detail(record.peer.as_ref().unwrap(), id);
            run_failure(record, &detail, self.fault);
        }
        Ok(())
    }
}

#[tokio::test]
async fn pool_reset_cases_accept_a_conforming_runner() {
    let subject = Fake::default();
    let root = tempfile::tempdir().unwrap();
    let report = run_suite_with(
        &subject,
        root.path(),
        SuiteOptions::new().only(|name| name.starts_with("pool_reset_")),
    )
    .await
    .unwrap();
    assert_eq!(report.cases.len(), 10);
    for result in report.cases {
        assert_eq!(result.outcome, CaseOutcome::Passed, "{}", result.case);
    }
}

#[tokio::test]
async fn pool_reset_accepts_each_way_a_runner_may_report_it() {
    for (name, fault) in [
        ("pool_reset_continuation_hold", "ends_at_hold"),
        ("pool_reset_queued_unsent", "head_keeps_the_earlier_run"),
        ("pool_reset_queued_unsent", "routing_names_its_refusal"),
        ("pool_reset_survives_restart", "head_keeps_the_earlier_run"),
    ] {
        let subject = Fake {
            fault,
            ..Fake::default()
        };
        let root = tempfile::tempdir().unwrap();
        let report = run_suite_with(
            &subject,
            root.path(),
            SuiteOptions::new().only(move |case| case == name),
        )
        .await
        .unwrap();
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name} / {fault}"
        );
    }
}

/// Nothing can be looked up then, and that isn't the runner's fault.
#[tokio::test]
async fn a_routing_refusal_without_a_run_leaves_the_queued_case_open() {
    let name = "pool_reset_queued_unsent";
    let subject = Fake {
        fault: "routing_names_no_run",
        ..Fake::default()
    };
    let root = tempfile::tempdir().unwrap();
    let report = run_suite_with(
        &subject,
        root.path(),
        SuiteOptions::new().only(move |case| case == name),
    )
    .await
    .unwrap();
    assert!(
        matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason: why }) if why.contains("names no run")),
        "{:?}",
        report.outcome(name)
    );
}

#[tokio::test]
async fn pool_reset_faults_fail_under_their_case_name() {
    for (name, fault, message) in [
        (
            "pool_reset_immediate_refusal",
            "drops",
            "refusal.detail pool_reset",
        ),
        (
            "pool_reset_queued_unsent",
            "changes",
            "run.result.error pool_reset",
        ),
        (
            "pool_reset_queued_unsent",
            "start_names_no_run",
            "omitted its run_id",
        ),
        (
            "pool_reset_queued_unsent",
            "earlier_run_takes_the_error",
            "for another run",
        ),
        (
            "pool_reset_terminal_limit",
            "head_keeps_the_earlier_run",
            "session.head.last_run_error did not report",
        ),
        (
            "pool_reset_terminal_limit",
            "changes",
            "run.result.error pool_reset",
        ),
        (
            "pool_reset_terminal_limit",
            "names_another_run",
            "run.status.error did not report",
        ),
        (
            "pool_reset_continuation_hold",
            "loses_hold",
            "run.status pool_reset",
        ),
        (
            "pool_reset_continuation_hold",
            "ends_at_hold_without_snapshot",
            "run.result.error pool_reset",
        ),
        (
            "pool_reset_waiting_send",
            "drops_waiting_send",
            "send.status.send_awaits pool_reset",
        ),
        (
            "pool_reset_not_invented",
            "invents",
            "refusal.detail pool_reset",
        ),
        (
            "pool_reset_cleared_on_new_refusal",
            "keeps_stale",
            "refusal.detail pool_reset",
        ),
        (
            "pool_reset_survives_restart",
            "loses_on_restart",
            "run.result.error pool_reset",
        ),
        (
            "pool_reset_does_not_time_retry",
            "uses_display_time",
            "changed next_ms",
        ),
        (
            "pool_reset_does_not_time_retry",
            "retries_early",
            "retried at the display time",
        ),
        (
            "pool_reset_malformed_ignored",
            "rejects_malformed",
            "expected a timed account refusal",
        ),
    ] {
        let subject = Fake {
            fault,
            ..Fake::default()
        };
        let root = tempfile::tempdir().unwrap();
        let report = run_suite_with(
            &subject,
            root.path(),
            SuiteOptions::new().only(move |case| case == name),
        )
        .await
        .unwrap();
        assert_eq!(report.cases.len(), 1);
        let outcome = report.outcome(name);
        assert!(
            matches!(outcome, Some(CaseOutcome::Failed { reason }) if reason.contains(message)),
            "{name} / {fault}: {outcome:?}"
        );
    }
}
