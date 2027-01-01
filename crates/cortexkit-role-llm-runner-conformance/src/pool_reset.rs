use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use cortexkit_role_llm_runner::{
    errors, ops,
    run::{RunError, RunState},
    send::{self, SendReply},
};
use serde_json::{json, Value};

use crate::{
    cases::{Case, Ending, Session},
    drive::{call, decode, expect_ok, send_params, send_status, wait_send_run, Mint, MAX_POLLS},
    subject::{Script, ScriptedPart, ScriptedTurn, NO_MODEL_HOLD},
    LlmRunnerSubject, RecordingRoutingPeer, Reply, RunnerRoute,
};

const LIMIT: &str = errors::ACCOUNT_LIMIT_EXHAUSTED;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn snapshot(resets_at_ms: u64) -> Value {
    json!({"accounts":2,"resets_at_ms":resets_at_ms,"limit_window":"future_window"})
}

fn routing_detail(recheck: u64, display: Option<&Value>) -> Value {
    let mut detail = json!({"reset_at_ms":recheck});
    if let Some(display) = display {
        detail["pool_reset"] = display.clone();
    }
    detail
}

fn check_snapshot(surface: &str, record: &Value, expected: Option<&Value>) -> Result<(), String> {
    if !record.is_object() {
        return Err(format!("{surface} missing account record: {record}"));
    }
    if record.get("pool_reset") != expected {
        return Err(format!(
            "{surface} pool_reset was {:?}, expected {expected:?}",
            record.get("pool_reset")
        ));
    }
    Ok(())
}

fn account_wait_code(code: &Value) -> bool {
    code.as_str().is_some_and(errors::is_account_wait)
}

async fn request<R: RunnerRoute>(route: &R, method: &str, params: Value) -> Result<Value, String> {
    expect_ok(method, call(route, method, params).await?)
}

pub(crate) async fn peer_for<S: LlmRunnerSubject>(
    subject: &S,
    session: &str,
    method: &str,
) -> Result<RecordingRoutingPeer, String> {
    let fixture = subject
        .routed_account_fixture(method)
        .await
        .map_err(|e| e.to_string())?;
    let peer = RecordingRoutingPeer::new(method, fixture).map_err(|e| e.to_string())?;
    subject
        .install_routing_peer(session, peer.clone())
        .await
        .map_err(|e| e.to_string())?;
    Ok(peer)
}

fn script() -> Script {
    Script {
        turns: vec![ScriptedTurn::new(vec![ScriptedPart::Text("Ready.".into())])],
    }
}

async fn send<S: LlmRunnerSubject>(
    subject: &S,
    session: &Session<S::Route>,
    id: &str,
    first: bool,
    wait: bool,
) -> Result<Reply, String>
where
    S::Route: RunnerRoute,
{
    let mut params = send_params(
        subject,
        &session.name,
        first,
        "Reply when an account is free.",
        id,
        Some("queue"),
    );
    if wait {
        params["wait_for_account"] = json!(true);
    }
    call(&session.route, ops::SESSION_SEND, params).await
}

async fn immediate<S: LlmRunnerSubject>(
    subject: &S,
    session: &Session<S::Route>,
    id: &str,
    recheck: u64,
    expected: Option<&Value>,
) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let before = now_ms();
    match send(subject, session, id, true, false).await? {
        Reply::Error(error) if errors::is_account_wait(&error.code) => {
            let detail = error.detail.ok_or("account refusal lost its detail")?;
            check_snapshot("refusal.detail", &detail, expected)?;
            // The recheck is relative to the refusal, not the timestamp shown to people.
            let after = now_ms();
            let seconds = detail["retry_after_s"]
                .as_u64()
                .ok_or("account refusal lost retry_after_s")?;
            if detail["retry_after_secs"].as_f64() != Some(seconds as f64)
                || !(recheck.saturating_sub(after) / 1_000
                    ..=recheck.saturating_sub(before).div_ceil(1_000))
                    .contains(&seconds)
                || detail.get("resets_at_ms").is_some()
            {
                return Err(format!(
                    "account refusal changed its recheck or invented a provider reset: {detail}"
                ));
            }
            Ok(Ending::Passed)
        }
        Reply::Response(body) if body["run_id"].is_string() => Ok(Ending::Inapplicable(
            "runner starts a run instead of refusing the send at once".into(),
        )),
        other => Err(format!("expected a timed account refusal, got {other:?}")),
    }
}

async fn pending<S: LlmRunnerSubject>(
    subject: &S,
    session: &Session<S::Route>,
    peer: &RecordingRoutingPeer,
    id: &str,
    recheck: u64,
    display: &Value,
    race_retry: bool,
) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let reply = expect_ok(
        "session.send",
        send(subject, session, id, true, true).await?,
    )?;
    if reply["state"] != "pending" {
        return Err(format!(
            "account wait did not keep the send pending: {reply}"
        ));
    }
    let receipt = request(
        &session.route,
        ops::SESSION_SEND_STATUS,
        json!({"send_id":id}),
    )
    .await?;
    let head = request(&session.route, ops::SESSION_HEAD, json!({})).await?;
    for (surface, record) in [
        ("session.send.send_awaits", &reply["send_awaits"]),
        ("send.status.send_awaits", &receipt["send_awaits"]),
        (
            "session.head.waiting_send.awaits",
            &head["waiting_send"]["awaits"],
        ),
    ] {
        check_snapshot(surface, record, Some(display))?;
        if record["next_ms"].as_u64() != Some(recheck) {
            return Err(format!("{surface} changed next_ms: {record}"));
        }
    }
    if race_retry {
        let display_time = display["resets_at_ms"].as_u64().unwrap();
        let admissions = || {
            peer.calls()
                .into_iter()
                .filter(|call| call.method == "route.account_for")
                .map(|call| call.body["admission_id"].clone())
                .collect::<Vec<_>>()
        };
        tokio::time::sleep(Duration::from_millis(
            display_time.saturating_sub(now_ms()) + 150,
        ))
        .await;
        let ids = admissions();
        // A send may use one question before storing, then take a fresh
        // durable admission. Repeating either question here is still early.
        if !matches!(ids.as_slice(), [_])
            && !matches!(ids.as_slice(), [first, second] if first != second)
        {
            return Err("runner retried at the display time, before the routing recheck".into());
        }
    }
    Ok(Ending::Passed)
}

async fn terminal_records<R: RunnerRoute>(
    route: &R,
    run: &str,
    display: &Value,
    failed_reset: Option<u64>,
    started: bool,
) -> Result<(), String> {
    let result = request(route, ops::RUN_RESULT, json!({"run_id":run})).await?;
    let status = request(route, ops::RUN_STATUS, json!({"run_id":run})).await?;
    let head = request(route, ops::SESSION_HEAD, json!({})).await?;
    for (surface, record, field) in [
        ("run.result.error", &result, "error"),
        ("run.status.error", &status, "error"),
        ("session.head.last_run_error", &head, "last_run_error"),
    ] {
        let run_state = if field == "error" {
            record
        } else {
            &record["last_run_state"]
        };
        // A run refused before it started needn't be the session's last run. Then the head
        // describes another run, which must not carry this refusal's snapshot (§6.8).
        if field == "last_run_error" && !started && run_state["run_id"] != run {
            if record[field].get("pool_reset").is_some() {
                return Err(format!(
                    "{surface} carries this refusal's pool_reset for another run: {record}"
                ));
            }
            continue;
        }
        // `run.status` answers for the run of the request and needn't repeat its ID (§6.1).
        let answers_for_it = run_state["run_id"] == run
            || (surface == "run.status.error" && run_state["run_id"].is_null());
        if !answers_for_it
            || run_state["state"] != "error"
            || !account_wait_code(&record[field]["provider_code"])
        {
            return Err(format!(
                "{surface} did not report this run's account error: {record}"
            ));
        }
        check_snapshot(surface, &record[field], Some(display))?;
        if record[field]["resets_at_ms"].as_u64() != failed_reset {
            return Err(format!(
                "{surface} changed the failed account's resets_at_ms: {record}"
            ));
        }
    }
    Ok(())
}

async fn queued_error<S: LlmRunnerSubject>(
    subject: &S,
    session: &Session<S::Route>,
    mint: &Mint,
    peer: &RecordingRoutingPeer,
    detail: Value,
) -> Result<Result<String, &'static str>, String>
where
    S::Route: RunnerRoute,
{
    if let Err(e) = subject.hold_next_model_step(&session.name).await {
        if e.to_string() == NO_MODEL_HOLD {
            return Ok(Err("adapter cannot hold the first model step"));
        }
        return Err(format!("holding first model request: {e}"));
    }
    let opening = mint.next("pool-reset-opening");
    let queued = mint.next("pool-reset-queued");
    let stage = async {
        expect_ok(
            "opening send",
            send(subject, session, &opening, true, false).await?,
        )?;
        subject
            .await_model_step(&session.name)
            .await
            .map_err(|e| e.to_string())?;
        let accepted = expect_ok(
            "queued send",
            send(subject, session, &queued, false, false).await?,
        )?;
        if accepted["state"] != "pending" {
            return Err(format!(
                "second send was not queued behind the first: {accepted}"
            ));
        }
        peer.set_pool_reset_refusal(detail);
        Ok(())
    }
    .await;
    let released = subject.release_model_step(&session.name).await;
    stage?;
    released.map_err(|e| e.to_string())?;
    for _ in 0..MAX_POLLS {
        let receipt = send_status(&session.route, &queued).await?;
        if receipt.state == send::states::NOT_DELIVERED {
            match receipt.reason.as_deref() {
                Some(send::REASON_START_REFUSED) => {
                    return receipt
                        .run_id
                        .map(Ok)
                        .ok_or_else(|| "queued refusal omitted its run_id".into());
                }
                // Routing's refusal has a name of its own (§9), and its receipt needn't name
                // a run. Without one, no record of this refusal can be looked up.
                Some(send::REASON_ROUTING_REFUSED) => {
                    return Ok(receipt
                        .run_id
                        .ok_or("the receipt of Routing's refusal names no run"));
                }
                _ => {}
            }
        }
        subject.pause().await;
    }
    Err(
        "queued send did not end unsent with routing_refused or start_refused at the account limit"
            .into(),
    )
}

async fn run_id<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
) -> Result<String, String>
where
    S::Route: RunnerRoute,
{
    let id = case.mint.next("pool-reset-send");
    let reply: SendReply = decode(
        "session.send",
        expect_ok(
            "session.send",
            send(case.subject, session, &id, true, false).await?,
        )?,
    )?;
    wait_send_run(case.subject, &session.route, case.declared, &id, &reply).await
}

async fn wait_for_state<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    route: &S::Route,
    run: &str,
    state: RunState,
) -> Result<Value, String>
where
    S::Route: RunnerRoute,
{
    for _ in 0..MAX_POLLS {
        let status = request(route, ops::RUN_STATUS, json!({"run_id":run})).await?;
        let actual = RunState::parse(status["state"].as_str().unwrap_or_default());
        if actual == state {
            return Ok(status);
        }
        if actual.is_terminal() {
            return Err(format!("expected {state:?}, got {status}"));
        }
        case.subject.pause().await;
    }
    Err(format!("did not see {state:?} for {run}"))
}

/// Whether the runner has asked for another account for the run.
fn continued(peer: &RecordingRoutingPeer) -> bool {
    peer.calls()
        .iter()
        .any(|call| call.method == "route.account_for" && call.body["mode"] == "continue")
}

async fn paused<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
    method: &str,
    recheck: u64,
    display: &Value,
) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let error = RunError::new("transient", "Plan limit reached", LIMIT)
        .with_resets_at_ms(recheck + 600_000)
        .with_limit_window("five_hour");
    let session = case
        .open(
            name,
            Script {
                turns: vec![ScriptedTurn::default().with_model_failure(error)],
            },
        )
        .await?;
    let peer = peer_for(case.subject, &session.name, method).await?;
    peer.set_pool_reset_hold(json!({"kind":"hold","routing_code":"account_pool_exhausted","detail":{}, "until_ms":recheck,"pool_reset":display}));
    let run = run_id(case, &session).await?;
    let mut paused_status = None;
    for _ in 0..MAX_POLLS {
        let status = request(&session.route, ops::RUN_STATUS, json!({"run_id":run})).await?;
        if status["state"] == "paused" && continued(&peer) {
            paused_status = Some(status);
            break;
        }
        if status["state"] == "error" && continued(&peer) {
            // A runner may end the run at the hold instead of pausing it (§12).
            terminal_records(&session.route, &run, display, Some(recheck + 600_000), true).await?;
            return Ok(Ending::Passed);
        }
        case.subject.pause().await;
    }
    let Some(status) = paused_status else {
        if continued(&peer) {
            return Err("runner did not stay paused after the continuation hold".into());
        }
        return Ok(Ending::Inapplicable(
            "runner did not use an account continuation for the provider limit".into(),
        ));
    };
    let head = request(&session.route, ops::SESSION_HEAD, json!({})).await?;
    let result = request(&session.route, ops::RUN_RESULT, json!({"run_id":run})).await?;
    let floor = status["resume_not_before_ms"].as_u64();
    if floor.is_none() || floor == display["resets_at_ms"].as_u64() {
        return Err(format!(
            "run.status lost its resume floor or timed it by the display snapshot: {status}"
        ));
    }
    for (surface, record) in [
        ("run.status", &status),
        ("session.head.last_run_state", &head["last_run_state"]),
        ("run.result", &result),
    ] {
        if surface == "run.result" && record.get("awaits").is_none() {
            continue;
        }
        check_snapshot(surface, &record["awaits"], Some(display))?;
        if record["awaits"]["next_ms"]
            .as_u64()
            .is_some_and(|next| Some(next) != floor)
        {
            return Err(format!(
                "{surface} next_ms differs from the resume floor: {record}"
            ));
        }
    }
    Ok(Ending::Passed)
}

pub(crate) async fn run<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let now = now_ms();
    let recheck = now + 120_000;
    let display = snapshot(now + 300_000);
    if name == "pool_reset_terminal_limit" {
        let session = case.open(name, script()).await?;
        let provider_reset = now + 600_000;
        let detail = routing_detail(recheck, Some(&display));
        if !case
            .subject
            .prepare_terminal_pool_reset(&session.name, &detail, provider_reset)
            .await
            .map_err(|e| e.to_string())?
        {
            return Ok(Ending::Inapplicable(
                "adapter cannot arrange a started run that ends at a limit".into(),
            ));
        }
        let run = run_id(case, &session).await?;
        wait_for_state(case, &session.route, &run, RunState::Error).await?;
        if case
            .subject
            .model_invocations(&session.name)
            .await
            .map_err(|e| e.to_string())?
            == 0
        {
            return Err("terminal limit fixture did not exercise a started model request".into());
        }
        terminal_records(&session.route, &run, &display, Some(provider_reset), true).await?;
        return Ok(Ending::Passed);
    }
    let describe = case.checked_describe().await?;
    let Some(method) = describe
        .routed_accounts
        .as_ref()
        .and_then(|methods| methods.first())
    else {
        return Ok(Ending::Inapplicable("no routed sign-in method".into()));
    };
    if name == "pool_reset_continuation_hold" {
        if !describe.declares(cortexkit_role_llm_runner::capabilities::RUN_AWAITS)
            || !case.subject.supports_model_failure_fixture()
        {
            return Ok(Ending::Inapplicable(
                "continuation check needs run_awaits and a scripted provider limit".into(),
            ));
        }
        let method = describe
            .routed_accounts
            .as_ref()
            .unwrap()
            .iter()
            .find(|method| method.as_str() == "oauth");
        return match method {
            Some(method) => paused(case, name, method, recheck, &display).await,
            None => Ok(Ending::Inapplicable(
                "continuation check needs a routed subscription sign-in".into(),
            )),
        };
    }
    if !case.subject.routing_peer_error_replies() {
        return Ok(Ending::Inapplicable(
            "adapter cannot send scripted routing ERROR frames".into(),
        ));
    }
    let session = case.open(name, script()).await?;
    let peer = peer_for(case.subject, &session.name, method).await?;
    if name == "pool_reset_queued_unsent" {
        let run = match queued_error(
            case.subject,
            &session,
            case.mint,
            &peer,
            routing_detail(recheck, Some(&display)),
        )
        .await?
        {
            Ok(run) => run,
            Err(why) => return Ok(Ending::Inapplicable(why.into())),
        };
        terminal_records(&session.route, &run, &display, None, false).await?;
        return Ok(Ending::Passed);
    }
    let sent = case.mint.next("pool-reset-send");
    match name {
        "pool_reset_waiting_send" | "pool_reset_does_not_time_retry" => {
            let race_retry = name == "pool_reset_does_not_time_retry";
            let display = if race_retry {
                snapshot(now_ms() + 2_000)
            } else {
                display
            };
            peer.set_pool_reset_refusal(routing_detail(recheck, Some(&display)));
            pending(
                case.subject,
                &session,
                &peer,
                &sent,
                recheck,
                &display,
                race_retry,
            )
            .await
        }
        "pool_reset_immediate_refusal" | "pool_reset_cleared_on_new_refusal" => {
            peer.set_pool_reset_refusal(routing_detail(recheck, Some(&display)));
            let first = immediate(case.subject, &session, &sent, recheck, Some(&display)).await?;
            if name == "pool_reset_cleared_on_new_refusal" && matches!(first, Ending::Passed) {
                peer.set_pool_reset_refusal(routing_detail(recheck, None));
                immediate(
                    case.subject,
                    &session,
                    &case.mint.next("pool-reset-new-refusal"),
                    recheck,
                    None,
                )
                .await
            } else {
                Ok(first)
            }
        }
        "pool_reset_malformed_ignored" | "pool_reset_not_invented" => {
            let malformed = json!({"accounts":2,"resets_at_ms":now + 300_000});
            peer.set_pool_reset_refusal(routing_detail(
                recheck,
                (name == "pool_reset_malformed_ignored").then_some(&malformed),
            ));
            immediate(case.subject, &session, &sent, recheck, None).await
        }
        _ => Err(format!("unknown pool reset case {name}")),
    }
}

pub(crate) async fn restart<S: LlmRunnerSubject>(
    subject: &S,
    work_dir: &Path,
    mint: &Mint,
) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    if !subject.routing_peer_error_replies() {
        return Ok(Ending::Inapplicable(
            "adapter cannot send scripted routing ERROR frames".into(),
        ));
    }
    let root = work_dir.join("pool-reset-restart");
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let handle = subject.spawn(&root).await.map_err(|e| e.to_string())?;
    let name = mint.next("pool_reset_survives_restart");
    let capability_route = subject
        .route(&handle, &subject.owner_stamp())
        .await
        .map_err(|e| e.to_string())?;
    let describe: cortexkit_role_llm_runner::describe::RoleDescribe = decode(
        "role.describe",
        request(&capability_route, ops::ROLE_DESCRIBE, json!({})).await?,
    )?;
    let Some(method) = describe
        .routed_accounts
        .as_ref()
        .and_then(|methods| methods.first())
    else {
        return Ok(Ending::Inapplicable("no routed sign-in method".into()));
    };
    subject
        .install_script(&name, script())
        .await
        .map_err(|e| e.to_string())?;
    let route = subject
        .session_route(&handle, &name, &subject.owner_stamp())
        .await
        .map_err(|e| e.to_string())?;
    let session = Session {
        name: name.clone(),
        route,
        first: None,
    };
    let peer = peer_for(subject, &name, method).await?;
    let display = snapshot(now_ms() + 300_000);
    let run = match queued_error(
        subject,
        &session,
        mint,
        &peer,
        routing_detail(now_ms() + 120_000, Some(&display)),
    )
    .await?
    {
        Ok(run) => run,
        Err(why) => return Ok(Ending::Inapplicable(why.into())),
    };
    terminal_records(&session.route, &run, &display, None, false).await?;
    drop(session);
    drop(capability_route);
    drop(handle);

    // A recheck after reboot must not be able to copy the old fixture again.
    peer.set_pool_reset_refusal(routing_detail(now_ms() + 120_000, None));
    let restarted = subject.restart(&root).await.map_err(|e| e.to_string())?;
    let route = subject
        .session_route(&restarted, &name, &subject.owner_stamp())
        .await
        .map_err(|e| e.to_string())?;
    terminal_records(&route, &run, &display, None, false).await?;
    Ok(Ending::Passed)
}

#[cfg(test)]
mod tests;
