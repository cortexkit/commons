//! Run starts use the directory named by the live scope epoch.

use cortexkit_role_llm_runner::{
    errors::{WorkdirMissingDetail, INVALID_PARAMS},
    ops,
    run::RunState,
    send::{SendReply, SendState, REASON_START_REFUSED},
};
use serde_json::Value;

use crate::{
    cases::{Case, Ending, Session},
    drive::{
        call, decode, expect_code, expect_error, expect_ok, head, holding, read_all,
        require_send_run, run_result, send_params, send_status, MAX_POLLS,
    },
    subject::{
        FollowsFolderScenario as Scenario, LlmRunnerSubject, Script, ScriptedTurn, NO_MODEL_HOLD,
    },
    RunnerRoute,
};

fn unavailable(scenario: Scenario) -> Ending {
    Ending::Inapplicable(format!(
        "adapter cannot arrange the {scenario:?} workdir fixture"
    ))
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

fn detail(path: &str) -> Value {
    serde_json::to_value(WorkdirMissingDetail::new(path)).expect("workdir detail serializes")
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
        _ => return Err(format!("unknown follows_folder case {name}")),
    };
    let mut session = case
        .open(
            name,
            Script {
                turns: (0..3)
                    .map(|_| ScriptedTurn::new(vec![case.mint.text("folder-answer").0]))
                    .collect(),
            },
        )
        .await?;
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
    if error.detail != Some(detail(path)) {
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
            return Ok(Ending::Inapplicable(NO_MODEL_HOLD.into()));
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
                    && error.detail == Some(detail(&path))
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
