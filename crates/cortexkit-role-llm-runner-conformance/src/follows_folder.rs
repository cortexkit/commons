//! Run starts use the directory named by the live scope epoch.

use std::{collections::BTreeSet, path::Path, pin::pin, time::Duration};

use cortexkit_role_harness::{CrashDriver, RouteStamp};
use cortexkit_role_llm_runner::{
    errors::{WorkdirMissingDetail, INVALID_PARAMS, TRANSIENT},
    ops,
    read::HeadMeta,
    run::RunState,
    send::{SendReply, SendState, REASON_START_REFUSED},
};
use futures_util::future::join;
use serde_json::{json, Value};

use crate::{
    cases::{Case, Ending, Session},
    drive::{
        call, checked_head, decode, expect_code, expect_error, expect_ok, head, holding, read_all,
        require_send_run, run_result, send_params, send_status, wait_run_end, wait_send_run_after,
        Mint, MAX_POLLS,
    },
    subject::{
        Capability, FollowsFolderEmptyScope as EmptyScope, FollowsFolderScenario as Scenario,
        LlmRunnerSubject, Script, ScriptedTurn, NO_MODEL_HOLD,
    },
    Reply, RunnerRoute,
};

pub(crate) const BARRIER_RESTART: &str = "follows_folder_head_barrier_restart";

fn script<S: LlmRunnerSubject>(case: &Case<'_, S>) -> Script {
    Script {
        turns: (0..3)
            .map(|_| ScriptedTurn::new(vec![case.mint.text("folder-answer").0]))
            .collect(),
    }
}

fn unavailable(scenario: Scenario) -> Ending {
    fixture_missing(&format!("arrange the {scenario:?} workdir fixture"))
}

async fn arrange<S: LlmRunnerSubject>(
    subject: &S,
    session: &str,
    scenario: Scenario,
) -> Result<Option<String>, String> {
    subject
        .arrange_follows_folder(session, scenario)
        .await
        .map_err(|error| format!("arranging {scenario:?} workdir: {error}"))
}

/// Whether a refusal names the missing folder. A runner that declares `causes`
/// has them in the same detail, and there `folder_missing` names it once more.
fn names_the_folder(detail: Option<&Value>, path: &str) -> bool {
    let Some(Value::Object(mut said)) = detail.cloned() else {
        return false;
    };
    let causes = said.remove("causes");
    let expected =
        serde_json::to_value(WorkdirMissingDetail::new(path)).expect("workdir detail serializes");
    Value::Object(said) == expected
        && causes
            .iter()
            .flat_map(|causes| causes.as_array().into_iter().flatten())
            .filter(|cause| cause["code"] == "folder_missing")
            .all(|cause| cause["values"]["folder"] == path)
}

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    let scenario = match name {
        "follows_folder_new_place" | "follows_folder_owner_silent" => Scenario::Moved,
        "follows_folder_missing_direct" => Scenario::Missing,
        "follows_folder_missing_queued" => Scenario::MissingBeforeQueuedStart,
        "follows_folder_file_in_its_place" => Scenario::File,
        "follows_folder_head_waits" | "follows_folder_head_queued_waits" => {
            return empty_scope(case, name, EmptyScope::Head).await;
        }
        "follows_folder_unknown_waits" | "follows_folder_unknown_queued_waits" => {
            return empty_scope(case, name, EmptyScope::Unknown).await;
        }
        "follows_folder_previously_local_waits"
        | "follows_folder_previously_local_queued_waits" => {
            return empty_scope(case, name, EmptyScope::PreviouslyLocal).await;
        }
        "follows_folder_known_folderless_runs" => {
            return empty_scope(case, name, EmptyScope::KnownFolderless).await;
        }
        "follows_folder_head_barrier_silent" | "follows_folder_head_barrier_old_stamp" => {
            return barrier(case, name).await;
        }
        "follows_folder_head_barrier_direct_start" | "follows_folder_head_barrier_queued_start" => {
            return in_flight(case, name, name.ends_with("queued_start")).await;
        }
        "follows_folder_foreign_waits" | "follows_folder_foreign_queued_waits" => {
            return foreign(case, name).await;
        }
        _ => return Err(format!("unknown follows_folder case {name}")),
    };
    let mut session = case.open(name, script(case)).await?;
    let subject = case.subject;
    let Some(initial) = arrange(subject, &session.name, Scenario::Initial).await? else {
        return Ok(unavailable(Scenario::Initial));
    };
    if scenario == Scenario::MissingBeforeQueuedStart {
        return queued(case, &session, &initial).await;
    }

    let first = completed(case, &mut session, &case.mint.next("first-workdir")).await?;
    if scenario == Scenario::Moved {
        return moved(case, &mut session, name, &initial, &first).await;
    }
    let Some(path) = arrange(subject, &session.name, scenario).await? else {
        return Ok(unavailable(scenario));
    };
    if initial == path {
        return Err("adapter reused the original workdir for a new epoch".into());
    }
    refused(case, &session, &path).await
}

async fn moved<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &mut Session<S::Route>,
    name: &str,
    initial: &str,
    first: &str,
) -> Result<Ending, String> {
    let subject = case.subject;
    let before = head(&session.route).await?;
    let (_, earlier) = read_all(&session.route).await?;
    if earlier.is_empty() {
        return Err("the original run left no messages to preserve".into());
    }
    let Some(path) = arrange(subject, &session.name, Scenario::Moved).await? else {
        return Ok(unavailable(Scenario::Moved));
    };
    if initial == path {
        return Err("adapter reused the original workdir for a new epoch".into());
    }
    observe(subject, &session.name, first, initial).await?;
    let prompt = case.mint.next("moved-workdir");
    let moved = completed(case, session, &prompt).await?;
    if moved == first {
        return Err("the next send reused the earlier run after the scope moved".into());
    }
    observe(subject, &session.name, &moved, &path).await?;
    let after = head(&session.route).await?;
    let (_, messages) = read_all(&session.route).await?;
    if after.history_version != before.history_version
        || after.incarnation != before.incarnation
        || messages.len() <= earlier.len()
        || earlier.iter().zip(&messages).any(|(old, new)| {
            old.mid != new.mid || old.ordinal != new.ordinal || old.message != new.message
        })
        || holding(&messages[earlier.len()..], &prompt) != 1
    {
        return Err("moving the workdir did not append to the same transcript".into());
    }

    if name == "follows_folder_owner_silent" {
        let Some(stored) = arrange(subject, &session.name, Scenario::OwnerSilent).await? else {
            return Ok(unavailable(Scenario::OwnerSilent));
        };
        if stored != path {
            return Err("silencing the owner changed the fixture's live workdir".into());
        }
        let silent = completed(case, session, &case.mint.next("silent-owner")).await?;
        if silent == moved {
            return Err("the send with a silent owner did not start a new run".into());
        }
        observe(subject, &session.name, &silent, &path).await?;
    }
    Ok(Ending::Passed)
}

async fn completed<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &mut Session<S::Route>,
    prompt: &str,
) -> Result<String, String> {
    let (_, end) = case.run_prompt(session, prompt).await?;
    let state = head(&session.route).await?.last_run_state;
    if !state.as_ref().is_some_and(|last| {
        last.run_id == end.run_id && RunState::parse(&last.state) == RunState::Completed
    }) {
        return Err(format!(
            "run {} did not complete normally: {state:?}",
            end.run_id
        ));
    }
    Ok(end.run_id)
}

async fn observe<S: LlmRunnerSubject>(
    subject: &S,
    session: &str,
    run: &str,
    path: &str,
) -> Result<(), String> {
    let actual = subject
        .follows_folder_run_workdir(session, run)
        .await
        .map_err(|error| format!("observing run {run} workdir: {error}"))?;
    if actual != path {
        return Err(format!("run {run} worked in {actual:?}, expected {path:?}"));
    }
    Ok(())
}

async fn refused<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    path: &str,
) -> Result<Ending, String> {
    let route = &session.route;
    let before = head(route).await?;
    let (_, earlier) = read_all(route).await?;
    let send_id = case.mint.next("refused-send");
    let params = case.params(session, &case.mint.next("refused-prompt"), &send_id, None);
    let reply = call(route, ops::SESSION_SEND, params).await?;
    let error = expect_error(ops::SESSION_SEND, reply)?;
    expect_code(ops::SESSION_SEND, &error, INVALID_PARAMS)?;
    if !names_the_folder(error.detail.as_ref(), path) {
        return Err(format!("wrong workdir_missing detail: {:?}", error.detail));
    }
    let after = head(route).await?;
    if before.last_run_state != after.last_run_state
        || before.last_ordinal != after.last_ordinal
        || earlier != read_all(route).await?.1
    {
        return Err("a direct workdir refusal wrote a message or a run".into());
    }
    Ok(Ending::Passed)
}

async fn queued<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    initial: &str,
) -> Result<Ending, String> {
    let subject = case.subject;
    let route = &session.route;
    let scenario = Scenario::MissingBeforeQueuedStart;
    let Some(path) = arrange(subject, &session.name, scenario).await? else {
        return Ok(unavailable(scenario));
    };
    if path == initial {
        return Err("adapter reused the original workdir for the queued epoch".into());
    }
    if let Err(error) = subject.hold_next_model_step(&session.name).await {
        if error.to_string() == NO_MODEL_HOLD {
            return Ok(fixture_missing(
                "hold a model step ahead of the queued start",
            ));
        }
        return Err(error.to_string());
    }
    let first_id = case.mint.next("first-send");
    let params = case.params(session, &case.mint.next("held-prompt"), &first_id, None);
    let first: SendReply = decode(
        ops::SESSION_SEND,
        expect_ok(
            ops::SESSION_SEND,
            call(route, ops::SESSION_SEND, params).await?,
        )?,
    )?;
    subject
        .await_model_step(&session.name)
        .await
        .map_err(|error| error.to_string())?;
    let first_run = require_send_run(subject, route, case.declared, &first_id, &first).await?;
    let model_count = || async {
        subject
            .model_invocations(&session.name)
            .await
            .map_err(|error| error.to_string())
    };
    let before = model_count().await?;
    let send_id = case.mint.next("queued-send");
    let params = send_params(
        subject,
        &session.name,
        false,
        &case.mint.next("queued-prompt"),
        &send_id,
        Some("queue"),
    );
    let pending: SendReply = decode(
        ops::SESSION_SEND,
        expect_ok(
            ops::SESSION_SEND,
            call(route, ops::SESSION_SEND, params).await?,
        )?,
    )?;
    if pending.send_state() != SendState::Pending || pending.delivered.is_some() {
        return Err(format!(
            "the second send did not wait behind the held run: {pending:?}"
        ));
    }
    subject
        .release_model_step(&session.name)
        .await
        .map_err(|error| error.to_string())?;

    for _ in 0..MAX_POLLS {
        let next = send_status(route, &send_id).await?;
        if next.send_state() == SendState::Pending {
            subject.pause().await;
            continue;
        }
        if run_result(route, &first_run).await?.run_state() != RunState::Completed {
            return Err("the run ahead of the queued refusal did not complete normally".into());
        }
        let run = next
            .run_id
            .as_deref()
            .filter(|run| !run.is_empty() && *run != first_run)
            .ok_or_else(|| format!("queued refusal has no run of its own: {next:?}"))?;
        let result = run_result(route, run).await?;
        if next.send_state() != SendState::NotDelivered
            || next.reason.as_deref() != Some(REASON_START_REFUSED)
            || next.delivered.is_some()
            || result.run_id != run
            || result.run_state() != RunState::Error
            || !result.error.as_ref().is_some_and(|error| {
                error.class == "permanent"
                    && error.provider_code == INVALID_PARAMS
                    && names_the_folder(error.detail.as_ref(), &path)
            })
            || model_count().await? != before
        {
            return Err(format!(
                "queued workdir refusal did not end without a model step: {next:?}; {result:?}"
            ));
        }
        return Ok(Ending::Passed);
    }
    Err("queued send never settled after its workdir became missing".into())
}

fn fixture_missing(what: &str) -> Ending {
    Ending::Skipped {
        missing: Vec::new(),
        reason: format!("adapter cannot {what}"),
    }
}

fn newer_epoch(old: &RouteStamp, new: &RouteStamp) -> Result<(), String> {
    if let (Some(old_scope), Some(new_scope)) = (&old.scope, &new.scope) {
        if old.principal == new.principal
            && old_scope.owner == new_scope.owner
            && old_scope.scope_ref == new_scope.scope_ref
            && new_scope.scope_epoch > old_scope.scope_epoch
        {
            return Ok(());
        }
    }
    Err("folder fixture did not raise the epoch of the same owner scope".into())
}

async fn epoch<S: LlmRunnerSubject>(
    subject: &S,
    session: &str,
    old: Option<&RouteStamp>,
    describe_available: bool,
) -> Result<Option<(RouteStamp, String)>, String> {
    let updated = subject
        .prepare_follows_folder_epoch(session, old, describe_available)
        .await
        .map_err(|error| format!("preparing a workdir epoch: {error}"))?;
    if let Some((stamp, path)) = &updated {
        if path.is_empty() || stamp.scope.is_none() {
            return Err("folder fixture returned an empty path or an unstamped route".into());
        }
        if let Some(old) = old {
            newer_epoch(old, stamp)?;
        }
    }
    Ok(updated)
}

async fn submit<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    prompt: &str,
    send_id: &str,
    delivery: Option<&str>,
) -> Result<Reply, String> {
    call(
        &session.route,
        ops::SESSION_SEND,
        case.params(session, prompt, send_id, delivery),
    )
    .await
}

fn send_reply(reply: Reply) -> Result<SendReply, String> {
    decode(ops::SESSION_SEND, expect_ok(ops::SESSION_SEND, reply)?)
}

fn pending(reply: &SendReply) -> Result<(), String> {
    if reply.send_state() != SendState::Pending || reply.delivered.is_some() {
        return Err(format!("queued send did not stay pending: {reply:?}"));
    }
    Ok(())
}

async fn assert_no_start<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    queued: bool,
) -> Result<Option<(String, String)>, String> {
    let route = &session.route;
    let before = head(route).await?;
    let (_, earlier) = read_all(route).await?;
    let model_count = || async {
        case.subject
            .model_invocations(&session.name)
            .await
            .map_err(|error| error.to_string())
    };
    let count = model_count().await?;
    let queued = if queued {
        let id = case.mint.next("queued-send");
        let prompt = case.mint.next("queued-wait");
        // The scalar queue mode is already the default for an ordinary send.
        // The list form explicitly accepts an idle-start send into the queue.
        let mut params = send_params(case.subject, &session.name, false, &prompt, &id, None);
        params["delivery"] = json!(["idle_start"]);
        let reply = call(route, ops::SESSION_SEND, params).await?;
        pending(&send_reply(reply)?)?;
        case.subject.pause().await;
        pending(&send_status(route, &id).await?)?;
        Some((id, prompt))
    } else {
        let prompt = case.mint.next("direct-wait");
        let id = case.mint.next("direct-send");
        let params = send_params(case.subject, &session.name, false, &prompt, &id, None);
        let direct = call(route, ops::SESSION_SEND, params).await?;
        let error = expect_error(ops::SESSION_SEND, direct)?;
        expect_code(ops::SESSION_SEND, &error, TRANSIENT)?;
        None
    };
    let after = head(route).await?;
    if before.last_run_state != after.last_run_state
        || before.last_ordinal != after.last_ordinal
        || earlier != read_all(route).await?.1
        || model_count().await? != count
    {
        return Err(
            "waiting for a local folder wrote a run or message, or invoked the model".into(),
        );
    }
    Ok(queued)
}

async fn empty_scope<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    label: &str,
    state: EmptyScope,
) -> Result<Ending, String> {
    let name = case.script_session(label, script(case)).await?;
    let subject = case.subject;
    let mut previous = None;
    if state == EmptyScope::PreviouslyLocal {
        let Some((stamp, path)) = epoch(subject, &name, None, true).await? else {
            return Ok(fixture_missing("set up an initial local workdir epoch"));
        };
        let mut session = case.open_stamped(name.clone(), &stamp).await?;
        let run = completed(case, &mut session, &case.mint.next("local-folder")).await?;
        observe(subject, &name, &run, &path).await?;
        previous = Some((stamp, path));
    }
    let Some(stamp) = subject
        .prepare_follows_folder_empty_scope(&name, state)
        .await
        .map_err(|error| format!("preparing an empty {state:?} scope: {error}"))?
    else {
        return Ok(fixture_missing(&format!(
            "arrange the {state:?} empty scope"
        )));
    };
    if let Some((old, _)) = &previous {
        newer_epoch(old, &stamp)?;
    }
    let mut session = case.open_stamped(name, &stamp).await?;
    if state == EmptyScope::KnownFolderless {
        let first = completed(case, &mut session, &case.mint.next("first-folderless")).await?;
        let next = completed(case, &mut session, &case.mint.next("next-folderless")).await?;
        if first == next {
            return Err("the second folderless send did not start its own run".into());
        }
        return Ok(Ending::Passed);
    }

    let Some((id, prompt)) =
        assert_no_start(case, &session, label.ends_with("queued_waits")).await?
    else {
        return Ok(Ending::Passed);
    };
    let Some((_, path)) = epoch(subject, &session.name, Some(&stamp), true).await? else {
        return Ok(fixture_missing("name a live workdir for a waiting send"));
    };
    if previous.is_some_and(|(_, original)| original == path) {
        return Err("the new workdir is the same as the earlier local one".into());
    }
    // Poll the original receipt without resending or opening another route
    // that would tell the runner about the new epoch.
    for _ in 0..MAX_POLLS {
        let status = send_status(&session.route, &id).await?;
        if status.send_state() == SendState::Pending {
            subject.pause().await;
            continue;
        }
        if status.send_state() == SendState::NotDelivered {
            return Err(format!(
                "the queued send was refused after a folder arrived: {status:?}"
            ));
        }
        let run = require_send_run(subject, &session.route, case.declared, &id, &status).await?;
        let result = run_result(&session.route, &run).await?;
        if result.run_state() == RunState::Completed {
            observe(subject, &session.name, &run, &path).await?;
            if holding(&read_all(&session.route).await?.1, &prompt) != 1 {
                return Err("the queued prompt did not enter the transcript exactly once".into());
            }
            return Ok(Ending::Passed);
        }
        if result.run_state().is_terminal() {
            return Err(format!(
                "the queued run ended without completing: {result:?}"
            ));
        }
        subject.pause().await;
    }
    Err("the queued send did not complete after the owner named a folder".into())
}

async fn foreign<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    label: &str,
) -> Result<Ending, String> {
    let name = case.script_session(label, script(case)).await?;
    let Some(stamp) = case
        .subject
        .prepare_follows_folder_foreign(&name)
        .await
        .map_err(|error| format!("preparing a foreign workdir: {error}"))?
    else {
        return Ok(fixture_missing(
            "import a session with a foreign workdir and a silent owner",
        ));
    };
    let session = case.open_stamped(name, &stamp).await?;
    assert_no_start(case, &session, label.ends_with("queued_waits")).await?;
    Ok(Ending::Passed)
}

struct LocalSession<R> {
    session: Session<R>,
    stamp: RouteStamp,
    path: String,
    run: String,
}

async fn local_session<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    label: &str,
) -> Result<Option<LocalSession<S::Route>>, String> {
    let name = case.script_session(label, script(case)).await?;
    let Some((stamp, path)) = epoch(case.subject, &name, None, true).await? else {
        return Ok(None);
    };
    let mut session = case.open_stamped(name, &stamp).await?;
    let run = completed(case, &mut session, &case.mint.next("initial-workdir")).await?;
    observe(case.subject, &session.name, &run, &path).await?;
    Ok(Some(LocalSession {
        session,
        stamp,
        path,
        run,
    }))
}

async fn acknowledge<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    local: &LocalSession<S::Route>,
    describe_available: bool,
) -> Result<Option<String>, String> {
    let Some((stamp, path)) = epoch(
        case.subject,
        &local.session.name,
        Some(&local.stamp),
        describe_available,
    )
    .await?
    else {
        return Ok(None);
    };
    if path == local.path {
        return Err("the head barrier fixture did not change the workdir".into());
    }
    let reader = case
        .open_stamped(local.session.name.clone(), &stamp)
        .await?;
    let meta = head(&reader.route).await?;
    if !meta.last_run_state.is_some_and(|last| {
        last.run_id == local.run && RunState::parse(&last.state) == RunState::Completed
    }) {
        return Err("the head barrier did not acknowledge the same settled session".into());
    }
    Ok(Some(path))
}

async fn probe_barrier<S: LlmRunnerSubject<Route: RunnerRoute>>(
    subject: &S,
    declared: &BTreeSet<Capability>,
    mint: &Mint,
    session: &Session<S::Route>,
    prior_run: &str,
    path: &str,
) -> Result<Ending, String> {
    // The new route could supply the workdir again. Using the old stamp is
    // what makes the start depend on the epoch that head already acknowledged.
    let prompt = mint.next("after-head-barrier");
    let id = mint.next("send");
    let params = send_params(subject, &session.name, false, &prompt, &id, None);
    let reply = send_reply(call(&session.route, ops::SESSION_SEND, params).await?)?;
    let end = wait_run_end(subject, &session.route, declared, Some(prior_run), &reply).await?;
    observe(subject, &session.name, &end.run_id, path).await?;
    Ok(Ending::Passed)
}

async fn barrier<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    label: &str,
) -> Result<Ending, String> {
    let Some(local) = local_session(case, label).await? else {
        return Ok(fixture_missing("set up an initial local workdir epoch"));
    };
    let Some(path) = acknowledge(case, &local, label.ends_with("old_stamp")).await? else {
        return Ok(fixture_missing("open a route at a newer workdir epoch"));
    };
    probe_barrier(
        case.subject,
        case.declared,
        case.mint,
        &local.session,
        &local.run,
        &path,
    )
    .await
}

pub(crate) async fn restart<S: LlmRunnerSubject<Route: RunnerRoute>>(
    subject: &S,
    driver: &mut CrashDriver<'_, S>,
    work_dir: &Path,
    declared: &BTreeSet<Capability>,
    mint: &Mint,
) -> Result<Ending, String> {
    let root = work_dir.join(BARRIER_RESTART);
    std::fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let handle = driver
        .spawn(&root)
        .await
        .map_err(|error| error.to_string())?;
    let case = Case {
        subject,
        handle: &handle,
        declared,
        mint,
    };
    let Some(local) = local_session(&case, BARRIER_RESTART).await? else {
        return Ok(fixture_missing("set up an initial local workdir epoch"));
    };
    let Some(path) = acknowledge(&case, &local, false).await? else {
        return Ok(fixture_missing(
            "open a route at a newer epoch while the scope service is silent",
        ));
    };
    let Session { name, route, first } = local.session;
    // An orderly stop could save an epoch that was only in memory when head
    // answered. Cut the process first so the restart tests the promise itself.
    if !subject
        .kill_runner(handle.inner())
        .await
        .map_err(|error| error.to_string())?
    {
        return Ok(fixture_missing(
            "stop the runner without flushing after the head barrier",
        ));
    }
    drop(route);
    drop(handle);
    let handle = subject
        .restart(&root)
        .await
        .map_err(|error| error.to_string())?;
    let route = subject
        .session_route(&handle, &name, &local.stamp)
        .await
        .map_err(|error| format!("opening the older stamp after restart: {error}"))?;
    let session = Session { name, route, first };
    probe_barrier(subject, declared, mint, &session, &local.run, &path).await
}

async fn held_head<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    local: &LocalSession<S::Route>,
) -> Result<Option<(Option<HeadMeta>, bool)>, String> {
    let subject = case.subject;
    let name = &local.session.name;
    let probe = async {
        if !subject
            .await_follows_folder_start(name)
            .await
            .map_err(|error| error.to_string())?
        {
            return Ok(None);
        }
        let Some((stamp, path)) = epoch(subject, name, Some(&local.stamp), false).await? else {
            return Ok(None);
        };
        if path == local.path {
            return Err("the in-flight head fixture did not change the workdir".into());
        }
        Ok(Some(stamp))
    }
    .await;
    // A runner may let the chat itself decide who opens a route to it, and a chat
    // whose start is held can answer nobody. So the opening is part of the request.
    let mut request = pin!(async {
        match probe {
            Ok(Some(stamp)) => {
                let reader = case.open_stamped(name.clone(), &stamp).await?;
                call(&reader.route, ops::SESSION_HEAD, json!({}))
                    .await
                    .map(Some)
            }
            Ok(None) => Ok(None),
            Err(error) => Err(error),
        }
    });
    // Give the request a chance to answer while the start is held, but do not
    // require it to answer in that window. Once released, the same request must answer;
    // a timeout alone never proves that it waited for the right reason.
    let early = tokio::time::timeout(Duration::from_secs(1), request.as_mut()).await;
    let released = subject
        .release_follows_folder_start(name)
        .await
        .map_err(|error| error.to_string());
    let (reply, held) = match early {
        Ok(reply) => (reply?, true),
        Err(_) => (request.await?, false),
    };
    if !released? {
        return Ok(None);
    }
    let Some(reply) = reply else { return Ok(None) };
    let meta = match reply {
        Reply::Response(body) => Some(checked_head(body)?),
        reply => {
            let error = expect_error(ops::SESSION_HEAD, reply)?;
            expect_code(ops::SESSION_HEAD, &error, TRANSIENT)?;
            None
        }
    };
    Ok(Some((meta, held)))
}

async fn in_flight<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    label: &str,
    queued: bool,
) -> Result<Ending, String> {
    let Some(local) = local_session(case, label).await? else {
        return Ok(fixture_missing("set up an initial local workdir epoch"));
    };
    let subject = case.subject;
    let session = &local.session;
    let id = case.mint.next("in-flight-send");
    let prompt = case.mint.next("in-flight-prompt");
    let mut waiting = None;
    let mut preceding_run = local.run.clone();
    if queued {
        if let Err(error) = subject.hold_next_model_step(&session.name).await {
            if error.to_string() == NO_MODEL_HOLD {
                return Ok(fixture_missing(
                    "hold a model step ahead of the queued start",
                ));
            }
            return Err(error.to_string());
        }
        let staged = async {
            let opener = case.mint.next("opening-send");
            let reply = submit(
                case,
                session,
                &case.mint.next("opening-prompt"),
                &opener,
                None,
            )
            .await?;
            subject
                .await_model_step(&session.name)
                .await
                .map_err(|error| error.to_string())?;
            preceding_run = require_send_run(
                subject,
                &session.route,
                case.declared,
                &opener,
                &send_reply(reply)?,
            )
            .await?;
            let reply = send_reply(submit(case, session, &prompt, &id, Some("queue")).await?)?;
            pending(&reply)?;
            Ok::<_, String>(reply)
        }
        .await;
        match staged {
            Ok(reply) => waiting = Some(reply),
            Err(error) => {
                let _ = subject.release_model_step(&session.name).await;
                return Err(error);
            }
        }
    }
    let armed = subject
        .hold_follows_folder_start(&session.name, queued)
        .await
        .map_err(|error| error.to_string());
    if !matches!(armed, Ok(true)) {
        if queued {
            subject
                .release_model_step(&session.name)
                .await
                .map_err(|error| error.to_string())?;
        }
        armed?;
        return Ok(fixture_missing(
            "hold a start between its folder check and its first run record",
        ));
    }
    let trigger = async {
        if let Some(reply) = waiting {
            subject
                .release_model_step(&session.name)
                .await
                .map_err(|error| error.to_string())?;
            Ok(Some(reply))
        } else {
            let reply = submit(case, session, &prompt, &id, None).await?;
            match reply {
                Reply::Error(ref error) if error.code == TRANSIENT => Ok(None),
                reply => send_reply(reply).map(Some),
            }
        }
    };
    let (started, observed) = tokio::time::timeout(
        Duration::from_secs(15),
        join(trigger, held_head(case, &local)),
    )
    .await
    .map_err(|_| "the start/head race did not settle".to_owned())?;
    let Some((meta, held)) = observed? else {
        return Ok(fixture_missing(
            "drive and release the held start while reading a newer epoch",
        ));
    };
    let started = started?;
    if let Some(meta) = meta {
        let last = meta
            .last_run_state
            .as_ref()
            .filter(|last| last.run_id != preceding_run);
        let safe = last.is_some_and(|last| {
            let state = RunState::parse(&last.state);
            matches!(state, RunState::Active | RunState::Paused) || (!held && state.is_terminal())
        });
        if !safe {
            return Err(format!(
                "session.head reported idle across the held start: {:?}",
                meta.last_run_state
            ));
        }
        let receipt =
            started.ok_or_else(|| "head reported a run for a refused start".to_owned())?;
        let run = wait_send_run_after(
            subject,
            &session.route,
            case.declared,
            &id,
            &receipt,
            Some(&preceding_run),
        )
        .await?;
        if last.is_none_or(|last| last.run_id != run) {
            return Err(format!(
                "session.head did not name the held start's run {run}"
            ));
        }
    }
    Ok(Ending::Passed)
}
