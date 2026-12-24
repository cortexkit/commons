//! Which plan's hooks count (llm-runner §10.2, "Hooks at acceptance"): a new
//! message and a new run ask those of the latest accepted plan, and a run that
//! is going on asks what is left of its own.

use std::path::Path;

use cortexkit_role_harness::CrashDriver;
use cortexkit_role_step_transform_provider::subscription::Hook;

use super::{
    messages::{kill, reopen},
    *,
};
use crate::{
    drive::{holding, wait_run_end},
    post_tool_hooks::key,
    send_helpers::{self, send_and_wait},
};

pub(crate) const RUN_REMOVED_RESTART: &str = "hooks_at_acceptance_run_removed_restart";

pub(super) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    match name.strip_prefix(ACCEPTANCE).unwrap_or_default() {
        "removed" => removed(case, name).await,
        "added" => added(case, name).await,
        "run_removed" => taken_mid_run(case, name, Change::Removed).await,
        "run_tools_narrowed" => taken_mid_run(case, name, Change::OtherTools).await,
        "run_grant_removed" => grant_mid_run(case, name).await,
        "run_ops_narrowed" => ops_mid_run(case, name).await,
        "run_added" => added_mid_run(case, name).await,
        _ => Err(format!("unknown case {name}")),
    }
}

/// How often the provider was asked about the message and about the call.
fn asked(
    provider: &ScriptedHookProvider,
    message: &str,
    tool: &ScriptedToolCall,
) -> Check<(usize, usize)> {
    Ok((
        provider.about(message)?.len(),
        provider.results_of(tool)?.len(),
    ))
}

async fn removed<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let provider = ScriptedHookProvider::new(case, "reader").reading();
    let (first, second) = (tool(case, "one"), tool(case, "two"));
    let turns = vec![calling(&first), text(case), calling(&second), text(case)];
    let hooks = std::slice::from_ref(&provider);
    let mut opened = match open(case, name, turns, hooks).await? {
        Ok(opened) => opened,
        Err(ending) => return Ok(ending),
    };
    let fields = Some(&opened.fields);
    let session = &mut opened.session;
    let none = Map::new();
    let message = marker(case);
    send_and_wait(case, session, fields, &message, &none).await?;
    if asked(&provider, &message, &first)? != (1, 1) {
        return Err("before the refresh the module wasn't asked once about each".into());
    }
    let refreshed = match refresh(case, session, &[]).await? {
        Ok(refreshed) => refreshed,
        Err(ending) => return Ok(ending),
    };
    let message = marker(case);
    send_and_wait(case, session, None, &message, &none).await?;
    let (messages, results) = asked(&provider, &message, &second)?;
    if (messages, results) != (0, 0) {
        return Err(format!(
            "after a refresh without the module it was still asked about {messages} new messages \
             and {results} results of the next run"
        ));
    }
    still_waits(case, session, &refreshed).await
}

async fn added<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let provider = ScriptedHookProvider::new(case, "reader").reading();
    let result = tool(case, "output");
    let turns = vec![text(case), calling(&result), text(case)];
    let mut opened = match open(case, name, turns, &[]).await? {
        Ok(opened) => opened,
        Err(ending) => return Ok(ending),
    };
    let fields = Some(&opened.fields);
    let session = &mut opened.session;
    let none = Map::new();
    send_and_wait(case, session, fields, &marker(case), &none).await?;
    let hooks = std::slice::from_ref(&provider);
    let refreshed = match refresh(case, session, hooks).await? {
        Ok(refreshed) => refreshed,
        Err(ending) => return Ok(ending),
    };
    let message = marker(case);
    send_and_wait(case, session, None, &message, &none).await?;
    let (messages, results) = asked(&provider, &message, &result)?;
    if (messages, results) != (1, 1) {
        return Err(format!(
            "after a refresh with a new module it was asked {messages} times about the next \
             message and {results} times about the next run's result, expected once each"
        ));
    }
    check_plan_ids(case, &provider, &opened.plan).await?;
    still_waits(case, session, &refreshed).await
}

/// What the refresh takes from the module while a run is going on.
#[derive(Clone, Copy, PartialEq)]
enum Change {
    Removed,
    /// The `tools` filter names another tool.
    OtherTools,
}

impl Change {
    fn to(self, provider: &ScriptedHookProvider) -> Vec<ScriptedHookProvider> {
        match self {
            Self::Removed => Vec::new(),
            Self::OtherTools => {
                let mut narrowed = provider.clone();
                for hook in &mut narrowed.hooks {
                    if hook.subscription.tools.is_some() {
                        let other = vec!["conformance_absent_tool".into()];
                        hook.subscription.tools = Some(other);
                    }
                }
                vec![narrowed]
            }
        }
    }
}

/// Send `message` and wait until the tool provider holds `held`.
async fn run_up_to<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    opened: &mut Opened<S::Route>,
    message: &str,
    held: &ScriptedToolCall,
) -> Check<cortexkit_role_llm_runner::send::SendReply> {
    let fields = Some(&opened.fields);
    let session = &mut opened.session;
    let sent = send_helpers::send(case, session, fields, message, &Map::new()).await?;
    case.subject
        .await_tool_call(&held.arguments)
        .await
        .map_err(|e| format!("waiting for the held call: {e}"))?;
    Ok(sent)
}

async fn release<S: LlmRunnerSubject>(case: &Case<'_, S>, held: &ScriptedToolCall) -> Check {
    case.subject
        .release_tool_call(&held.arguments)
        .await
        .map_err(|e| format!("releasing the held call: {e}"))
}

fn held_tool(case: &Case<'_, impl LlmRunnerSubject>, result: &str) -> ScriptedToolCall {
    let mut held = tool(case, result);
    held.hold = true;
    held
}

const STILL_ASKED: &str = "the module was asked about a result after the refresh took the hook \
     away: in a run that is going on, what is taken away counts at once";

/// A run asks the module about its first call. While its second call runs, the
/// hook is taken away, and the module isn't asked about that call.
async fn taken_mid_run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
    change: Change,
) -> Check<Ending> {
    let provider = ScriptedHookProvider::new(case, "reader").reading();
    let (first, second) = (tool(case, "one"), held_tool(case, "two"));
    let turns = vec![calling(&first), calling(&second), text(case)];
    let hooks = std::slice::from_ref(&provider);
    let mut opened = match open(case, name, turns, hooks).await? {
        Ok(opened) => opened,
        Err(ending) => return Ok(ending),
    };
    let sent = run_up_to(case, &mut opened, &marker(case), &second).await?;
    if provider.results_of(&first)?.len() != 1 {
        return Err("the module wasn't asked once about the run's first result".into());
    }
    let session = &opened.session;
    let refreshed = refresh(case, session, &change.to(&provider)).await;
    release(case, &second).await?;
    let refreshed = match refreshed? {
        Ok(refreshed) => refreshed,
        Err(ending) => return Ok(ending),
    };
    wait_run_end(case.subject, &session.route, case.declared, None, &sent).await?;
    if !provider.results_of(&second)?.is_empty() {
        return Err(STILL_ASKED.into());
    }
    still_waits(case, session, &refreshed).await
}

/// The same across a restart between the refresh and the next call.
pub(crate) async fn restart<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    driver: &mut CrashDriver<'_, S>,
    work_dir: &Path,
) -> Check<Ending> {
    let root = work_dir.join(RUN_REMOVED_RESTART);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let handle = driver.spawn(&root).await.map_err(|e| e.to_string())?;
    let before = Case {
        handle: &handle,
        ..*case
    };
    let provider = ScriptedHookProvider::new(case, "reader").reading();
    let first = tool(case, "one");
    let second = held_tool(case, "two");
    let third = tool(case, "three");
    let turns = [&first, &second, &third].map(calling);
    let turns = turns.into_iter().chain([text(case)]).collect();
    let hooks = std::slice::from_ref(&provider);
    let mut opened = match open(&before, RUN_REMOVED_RESTART, turns, hooks).await? {
        Ok(opened) => opened,
        Err(ending) => return Ok(ending),
    };
    run_up_to(&before, &mut opened, &marker(case), &second).await?;
    if provider.results_of(&first)?.len() != 1 {
        return Err("the module wasn't asked once about the run's first result".into());
    }
    let refreshed = refresh(&before, &opened.session, &[]).await?;
    let killed = kill(case, handle.inner()).await?;
    release(case, &second).await?;
    if let Err(ending) = refreshed {
        return Ok(ending);
    }
    if let Some(ending) = killed {
        return Ok(ending);
    }
    let name = opened.session.name.clone();
    drop(opened);
    drop(handle);
    let (_handle, session) = reopen(case, &root, name).await?;
    let mut ended = false;
    for _ in 0..MAX_POLLS {
        let last = head(&session.route).await?.last_run_state;
        ended = last.is_some_and(|last| RunState::parse(&last.state).is_terminal());
        if ended {
            break;
        }
        case.subject.pause().await;
    }
    if !ended {
        return Err("the run did not end after the restart".into());
    }
    if provider.results_of(&second)?.len() + provider.results_of(&third)?.len() > 0 {
        return Err(format!("after the restart, {STILL_ASKED}"));
    }
    if case.subject.tool_invocations(&third.arguments).await == 0 {
        return Ok(Ending::PassedWithInapplicableRule(
            "the run didn't go on after the restart, so it made no call that a hook could see"
                .into(),
        ));
    }
    Ok(Ending::Passed)
}

/// The grant is taken away while the second call runs: the module is still
/// asked, and its `replace` is disallowed.
async fn grant_mid_run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let keys = [key(case), key(case)];
    let provider = ScriptedHookProvider::new(case, "hide");
    let grant = UserGrant::post_tool(provider.module(), vec![SCRIPTED_TOOL.into()]);
    // Every text it sees is replaced as a whole, whichever key it holds.
    let script = HookScript::ReplaceAll("[hidden]".into());
    let provider = provider
        .on(Hook::PostTool, vec![Op::Replace], script)
        .granted(grant)
        .passing_when_unavailable();
    let (first, second) = (tool(case, &keys[0]), held_tool(case, &keys[1]));
    let turns = vec![calling(&first), calling(&second), text(case)];
    let hooks = std::slice::from_ref(&provider);
    let mut opened = match open(case, name, turns, hooks).await? {
        Ok(opened) => opened,
        Err(ending) => return Ok(ending),
    };
    let sent = run_up_to(case, &mut opened, &marker(case), &second).await?;
    let mut ungranted = provider.clone();
    ungranted.grants.clear();
    let session = &opened.session;
    let refreshed = refresh(case, session, &[ungranted]).await;
    release(case, &second).await?;
    let refreshed = match refreshed? {
        Ok(refreshed) => refreshed,
        Err(ending) => return Ok(ending),
    };
    wait_run_end(case.subject, &session.route, case.declared, None, &sent).await?;
    for (tool, which) in [(&first, "first"), (&second, "second")] {
        let times = provider.results_of(tool)?.len();
        if times != 1 {
            return Err(format!(
                "the module was asked {times} times about the {which} result, expected once"
            ));
        }
    }
    let (_, messages) = read_all(&session.route).await?;
    if holding(&messages, &keys[0]) > 0 {
        return Err("the replace of the first result, with the grant, wasn't applied".into());
    }
    if holding(&messages, &keys[1]) == 0 {
        return Err(
            "a replace changed the second result although the refresh had taken the grant away"
                .into(),
        );
    }
    still_waits(case, session, &refreshed).await
}

/// The module may only read once the second call runs: it is still asked, and
/// its `append` is disallowed.
async fn ops_mid_run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let added = key(case);
    let provider = ScriptedHookProvider::new(case, "tags")
        .on(
            Hook::PostTool,
            vec![Op::Append],
            HookScript::Append(added.clone()),
        )
        .passing_when_unavailable();
    let (first, second) = (tool(case, "one"), held_tool(case, "two"));
    let turns = vec![calling(&first), calling(&second), text(case)];
    let hooks = std::slice::from_ref(&provider);
    let mut opened = match open(case, name, turns, hooks).await? {
        Ok(opened) => opened,
        Err(ending) => return Ok(ending),
    };
    let sent = run_up_to(case, &mut opened, &marker(case), &second).await?;
    let mut reading = provider.clone();
    for hook in &mut reading.hooks {
        hook.subscription.ops.clear();
    }
    let session = &opened.session;
    let refreshed = refresh(case, session, &[reading]).await;
    release(case, &second).await?;
    let refreshed = match refreshed? {
        Ok(refreshed) => refreshed,
        Err(ending) => return Ok(ending),
    };
    wait_run_end(case.subject, &session.route, case.declared, None, &sent).await?;
    for (tool, which) in [(&first, "first"), (&second, "second")] {
        let times = provider.results_of(tool)?.len();
        if times != 1 {
            return Err(format!(
                "the module was asked {times} times about the {which} result, expected once"
            ));
        }
    }
    let (_, messages) = read_all(&session.route).await?;
    match holding(&messages, &added) {
        0 => Err("the append to the first result, which both plans name, wasn't applied".into()),
        1 => still_waits(case, session, &refreshed).await,
        _ => Err(
            "an append changed the second result although the refresh had taken the operation away"
                .into(),
        ),
    }
}

/// A module added while a run is going on waits for the next run.
async fn added_mid_run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let provider = ScriptedHookProvider::new(case, "reader").reading();
    let (first, second) = (held_tool(case, "one"), tool(case, "two"));
    let turns = vec![calling(&first), text(case), calling(&second), text(case)];
    let mut opened = match open(case, name, turns, &[]).await? {
        Ok(opened) => opened,
        Err(ending) => return Ok(ending),
    };
    let sent = run_up_to(case, &mut opened, &marker(case), &first).await?;
    let session = &mut opened.session;
    let refreshed = refresh(case, session, std::slice::from_ref(&provider)).await;
    release(case, &first).await?;
    let refreshed = match refreshed? {
        Ok(refreshed) => refreshed,
        Err(ending) => return Ok(ending),
    };
    wait_run_end(case.subject, &session.route, case.declared, None, &sent).await?;
    if provider.times() > 0 {
        return Err(
            "a module that a refresh added was asked in the run that was going on: what is added \
             waits for the next run"
                .into(),
        );
    }
    let message = marker(case);
    send_and_wait(case, session, None, &message, &Map::new()).await?;
    let (messages, results) = asked(&provider, &message, &second)?;
    if (messages, results) != (1, 1) {
        return Err(format!(
            "in the run after the refresh the new module was asked {messages} times about the \
             message and {results} times about the result, expected once each"
        ));
    }
    still_waits(case, session, &refreshed).await
}
