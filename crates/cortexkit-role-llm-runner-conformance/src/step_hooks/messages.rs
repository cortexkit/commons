//! A provider with the user's grant changes the user's own message
//! (llm-runner §11.2), and is asked last about a result (step-transform §5).

use std::path::Path;

use cortexkit_role_harness::CrashDriver;
use cortexkit_role_llm_runner::{
    content_digest::sha256_hex, display::DisplayPart, errors, live::LiveSubscribeRequest,
    subscribe::SubscribeFrom, tool_result_limit::HookedResult,
};
use cortexkit_role_step_transform_provider::{
    answer::apply_to_result, errors::runner_codes, hook::Subject, subscription::Hook,
};
use cortexkit_role_tool_provider::result::{ContentPart, ToolResult};

use super::*;
use crate::{
    display::display_walk,
    drive::{expect_error, expect_field, run_result, wait_run_end},
    host_history::walk_older,
    post_tool_hooks::{check_stored, key, stored},
    route::{Reply, SubscribeOutcome},
    send_helpers::{self, send_and_wait},
    Capability,
};

pub(crate) const REPLACE_RESTART: &str = "pre_user_replace_restart";

/// What [`hide`] leaves where the secret was.
const HIDDEN: &str = "[hidden]";

/// A message with a secret between two harmless ends.
struct Message {
    marker: String,
    key: String,
}

impl Message {
    fn new(case: &Case<'_, impl LlmRunnerSubject>) -> Self {
        Self {
            marker: marker(case),
            key: key(case),
        }
    }

    fn sent(&self) -> String {
        format!("{} call {} today", self.marker, self.key)
    }

    fn hidden(&self) -> String {
        format!("{} call {HIDDEN} today", self.marker)
    }
}

pub(super) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    match name.strip_prefix(REPLACE).unwrap_or(name) {
        "everywhere" => replaced_everywhere(case, name).await,
        "queued" => while_busy(case, name, "queue").await,
        "steer" if !case.declared.contains(&Capability::Steer) => Ok(Ending::Inapplicable(
            "the runner does not declare steer".into(),
        )),
        "steer" => while_busy(case, name, "steer").await,
        "reduction_owner" => reduction_owner(case, name).await,
        "ungranted_plan" => ungranted_plan(case, name).await,
        "ungranted_answer" => ungranted_answer(case, name).await,
        "picture" => picture(case, name).await,
        RESULT_LAST => asked_last(case, name).await,
        _ => Err(format!("unknown case {name}")),
    }
}

/// `changed_by` is exactly `modules` on the message with `marker`, on every
/// surface the runner serves, and no other message has it.
async fn check_changed_by<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    route: &S::Route,
    marker: &str,
    modules: &[&str],
) -> Check {
    let check = |surface: &str, mid: &str, ours: bool, found: &[String]| {
        let expected = if ours { modules } else { &[] };
        if found == expected {
            return Ok(());
        }
        Err(format!(
            "{surface} says changed_by {found:?} for {} {mid}, expected {expected:?}",
            if ours {
                "the message the providers changed,"
            } else {
                "another message,"
            }
        ))
    };
    let (_, messages) = read_all(route).await?;
    let mid = messages
        .iter()
        .find(|message| message.message.to_string().contains(marker))
        .map(|message| message.mid.clone())
        .ok_or("session.read doesn't list the message")?;
    for message in &messages {
        check(
            "session.read",
            &message.mid,
            message.mid == mid,
            &message.changed_by,
        )?;
        message
            .check_changed_by(message.role.as_deref().unwrap_or("user"))
            .map_err(|e| format!("session.read, {}: {e}", message.mid))?;
    }
    if case.declared.contains(&Capability::HostHistory) {
        let page = walk_older(route).await?;
        for entry in &page {
            check(
                "session.history",
                &entry.mid,
                entry.mid == mid,
                &entry.changed_by,
            )?;
        }
    }
    if case.declared.contains(&Capability::HistoryDisplay) {
        for entry in display_walk(route, None).await? {
            let found = &entry.row.changed_by;
            check("the display history", &entry.mid, entry.mid == mid, found)?;
        }
    }
    if case.declared.contains(&Capability::LiveEvents) {
        let mut seen = Vec::new();
        for (kind, event_mid, found) in message_events(route).await? {
            if event_mid == mid {
                seen.push(kind.clone());
            }
            check(&kind, &event_mid, event_mid == mid, &found)?;
        }
        for kind in ["message_started", "message_finished"] {
            if !seen.iter().any(|seen| seen == kind) {
                return Err(format!("the live stream has no {kind} for the message"));
            }
        }
    }
    Ok(())
}

/// Each `message_started` and `message_finished` of a replay from the start:
/// its type, `mid` and `changed_by`.
async fn message_events<R: RunnerRoute>(route: &R) -> Check<Vec<(String, String, Vec<String>)>> {
    let params = json!(LiveSubscribeRequest::new(SubscribeFrom::Start));
    let events = match route.subscribe(params).await {
        Ok(SubscribeOutcome::Events(events)) => events,
        Ok(SubscribeOutcome::Refused(error)) => {
            return Err(format!("session.subscribe was refused {}", error.code))
        }
        Err(error) => return Err(format!("session.subscribe: {}", error.message)),
    };
    Ok(events
        .iter()
        .map(|frame| &frame["event"])
        .filter(|event| event["type"] == "message_started" || event["type"] == "message_finished")
        .map(|event| {
            let text = |member: &str| event[member].as_str().unwrap_or_default().to_owned();
            let modules = event["changed_by"].as_array().into_iter().flatten();
            let modules = modules.map(|m| m.as_str().unwrap_or_default().to_owned());
            (text("type"), text("mid"), modules.collect())
        })
        .collect())
}

/// The provider was asked about the message once, with the text it was sent.
fn asked_once(provider: &ScriptedHookProvider, message: &Message, blocks: &[String]) -> Check {
    let asked = provider.about(&message.marker)?;
    if asked != [blocks.to_vec()] {
        return Err(format!(
            "{} was asked {} times about the message{}",
            provider.module,
            asked.len(),
            if asked.len() == 1 {
                ", with another text than expected"
            } else {
                ", expected once"
            }
        ));
    }
    Ok(())
}

/// Nothing holds the secret, the new text is stored, and `changed_by` names
/// the provider.
async fn check_replaced<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    handle: &S::Handle,
    session: &Session<S::Route>,
    message: &Message,
    provider: &ScriptedHookProvider,
) -> Check<Ending> {
    asked_once(provider, message, &[message.sent()])?;
    let entry = settled(case, &session.route, &message.marker).await?;
    let seen = everywhere(case, handle, session).await?;
    seen.hold_no_piece(&message.key)?;
    if !entry.message.to_string().contains(&message.hidden()) {
        return Err("the stored message isn't the provider's text".into());
    }
    if let Ok(requests) = case.subject.raw_model_requests(&session.name).await {
        let sent = |body: &[u8]| String::from_utf8_lossy(body).contains(&message.hidden());
        if !requests.iter().any(|request| sent(&request.body)) {
            return Err("no model request carries the provider's text".into());
        }
    }
    check_changed_by(case, &session.route, &message.marker, &[&provider.module]).await?;
    Ok(seen.ending())
}

async fn replaced_everywhere<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let message = Message::new(case);
    let provider = ScriptedHookProvider::new(case, "hide").hiding_in_messages(&message.key);
    let turns = vec![text(case), text(case)];
    let mut opened = match open(case, name, turns, std::slice::from_ref(&provider)).await? {
        Ok(opened) => opened,
        Err(ending) => return Ok(ending),
    };
    let fields = Some(&opened.fields);
    let session = &mut opened.session;
    let none = Map::new();
    send_and_wait(case, session, fields, &message.sent(), &none).await?;
    // A message without the secret goes through the provider unchanged.
    send_and_wait(case, session, None, &marker(case), &none).await?;
    check_replaced(case, case.handle.inner(), session, &message, &provider).await
}

/// A first run that waits at its first model answer, and then the message,
/// under `delivery`.
async fn send_while_busy<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    opened: &mut Opened<S::Route>,
    message: &Message,
    delivery: &str,
) -> Check {
    let name = opened.session.name.clone();
    let held = |e| format!("holding the model's answer: {e}");
    case.subject
        .hold_next_model_step(&name)
        .await
        .map_err(held)?;
    let fields = Some(&opened.fields);
    let first = marker(case);
    send_helpers::send(case, &mut opened.session, fields, &first, &Map::new()).await?;
    case.subject.await_model_step(&name).await.map_err(held)?;
    let extra = Map::from_iter([("delivery".to_owned(), json!(delivery))]);
    send_helpers::send(case, &mut opened.session, None, &message.sent(), &extra).await?;
    Ok(())
}

async fn while_busy<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
    delivery: &str,
) -> Check<Ending> {
    let message = Message::new(case);
    let provider = ScriptedHookProvider::new(case, "hide").hiding_in_messages(&message.key);
    let result = tool(case, "tool output");
    let turns = vec![calling(&result), text(case), text(case)];
    let mut opened = match open(case, name, turns, std::slice::from_ref(&provider)).await? {
        Ok(opened) => opened,
        Err(ending) => return Ok(ending),
    };
    send_while_busy(case, &mut opened, &message, delivery).await?;
    let session = &opened.session;
    // The provider has answered by the time the send is, so nothing of the
    // waiting message may hold the secret.
    if !provider.about(&message.marker)?.is_empty() {
        everywhere(case, case.handle.inner(), session)
            .await?
            .hold_no_piece(&message.key)
            .map_err(|e| format!("while the message waits: {e}"))?;
    }
    case.subject
        .release_model_step(&session.name)
        .await
        .map_err(|e| format!("releasing the model's answer: {e}"))?;
    settled(case, &session.route, &message.marker).await?;
    check_replaced(case, case.handle.inner(), session, &message, &provider).await
}

/// A message waits in the queue, the runner is killed and restarted, and the
/// message runs.
pub(crate) async fn restart<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    driver: &mut CrashDriver<'_, S>,
    work_dir: &Path,
) -> Check<Ending> {
    let root = work_dir.join(REPLACE_RESTART);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let handle = driver.spawn(&root).await.map_err(|e| e.to_string())?;
    let first = Case {
        handle: &handle,
        ..*case
    };
    let message = Message::new(case);
    let provider = ScriptedHookProvider::new(case, "hide").hiding_in_messages(&message.key);
    let turns = vec![text(case), text(case), text(case)];
    let hooks = std::slice::from_ref(&provider);
    let mut opened = match open(&first, REPLACE_RESTART, turns, hooks).await? {
        Ok(opened) => opened,
        Err(ending) => return Ok(ending),
    };
    send_while_busy(&first, &mut opened, &message, "queue").await?;
    let killed = kill(case, handle.inner()).await?;
    let name = opened.session.name.clone();
    // The answer the killed runner waited for goes nowhere.
    let _ = case.subject.release_model_step(&name).await;
    if let Some(ending) = killed {
        return Ok(ending);
    }
    drop(opened);
    drop(handle);
    let (handle, session) = reopen(case, &root, name).await?;
    settled(case, &session.route, &message.marker).await?;
    check_replaced(case, &handle, &session, &message, &provider)
        .await
        .map_err(|e| format!("after the restart: {e}"))
}

/// Kill the runner; `Some` when the adapter can't.
pub(super) async fn kill<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    handle: &S::Handle,
) -> Check<Option<Ending>> {
    let killed = case
        .subject
        .kill_runner(handle)
        .await
        .map_err(|e| format!("kill_runner: {e}"))?;
    Ok((!killed)
        .then(|| Ending::Inapplicable("the adapter can't kill the runner (kill_runner)".into())))
}

/// The session on a runner restarted on the same root.
pub(super) async fn reopen<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    root: &Path,
    name: String,
) -> Check<(S::Handle, Session<S::Route>)> {
    // The harness itself, because the driver restarts only what it killed.
    let handle = case
        .subject
        .restart(root)
        .await
        .map_err(|e| e.to_string())?;
    let route = case
        .subject
        .session_route(&handle, &name, &case.subject.owner_stamp())
        .await
        .map_err(|e| e.to_string())?;
    let session = Session {
        name,
        route,
        first: Some(Default::default()),
    };
    Ok((handle, session))
}

/// The reduction owner stands first in the plan and is asked after the granted
/// provider.
async fn reduction_owner<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let message = Message::new(case);
    let note = format!(" ({})", case.mint.next("noted"));
    let mut owner = ScriptedHookProvider::new(case, "owner").on(
        Hook::PreUser,
        vec![Op::Append],
        HookScript::Append(note.clone()),
    );
    owner.reduction_owner = true;
    let hider = ScriptedHookProvider::new(case, "hide").hiding_in_messages(&message.key);
    let hooks = [owner, hider];
    let mut opened = match open(case, name, vec![text(case)], &hooks).await? {
        Ok(opened) => opened,
        Err(ending) => return Ok(ending),
    };
    let [owner, hider] = &hooks;
    let named = opened
        .plan
        .get("compaction_item")
        .map(|item| &item["provider"]);
    if named != Some(&json!(owner.module)) {
        return Err(
            "the adapter's plan doesn't name the reduction owner in compaction_item".into(),
        );
    }
    let session = &mut opened.session;
    let fields = Some(&opened.fields);
    send_and_wait(case, session, fields, &message.sent(), &Map::new()).await?;
    asked_once(hider, &message, &[message.sent()])?;
    asked_once(owner, &message, &[message.hidden()])
        .map_err(|e| format!("the reduction owner gets the granted provider's text: {e}"))?;
    let entry = settled(case, &session.route, &message.marker).await?;
    if !entry
        .message
        .to_string()
        .contains(&(message.hidden() + &note))
    {
        return Err("the stored message isn't what both providers made of it".into());
    }
    let seen = everywhere(case, case.handle.inner(), session).await?;
    seen.hold_no_piece(&message.key)?;
    check_changed_by(case, &session.route, &message.marker, &[&hider.module]).await?;
    Ok(seen.ending())
}

/// A plan that subscribes a provider without a grant to `replace` on
/// `pre_user` is refused.
async fn ungranted_plan<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let message = Message::new(case);
    let provider = ScriptedHookProvider::new(case, "hide").on(
        Hook::PreUser,
        vec![Op::Replace],
        hide(&message.key),
    );
    let hooks = std::slice::from_ref(&provider);
    let opened = match open(case, name, vec![text(case)], hooks).await? {
        Ok(opened) => opened,
        Err(ending) => return Ok(ending),
    };
    let fields = Some(&opened.fields);
    let session = &opened.session;
    let send_id = case.mint.next("send");
    let sent = message.sent();
    let params = send_helpers::params(case, session, fields, &sent, &send_id, &Map::new());
    let what = "a plan with an ungranted replace on pre_user";
    let reply = call(&session.route, ops::SESSION_SEND, params).await?;
    let error = expect_error(what, reply)?;
    let field = runner_codes::PLAN_STEP_TRANSFORM_ITEMS;
    expect_field(what, &error, errors::INVALID_PARAMS, field)?;
    let problem = error.detail.as_ref().map(|detail| &detail["problem"]);
    if problem != Some(&json!("replace_not_reduction_owner")) {
        return Err(format!("{what} was refused with the problem {problem:?}"));
    }
    if provider.times() > 0 {
        return Err(format!("{what} was refused, but its provider was asked"));
    }
    Ok(Ending::Passed)
}

/// An answer with a `replace` that the provider may not give changes nothing,
/// and `on_unavailable` decides.
async fn ungranted_answer<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    for passes in [true, false] {
        let message = Message::new(case);
        let mut provider = ScriptedHookProvider::new(case, "hide").on(
            Hook::PreUser,
            vec![Op::Append],
            hide(&message.key),
        );
        if passes {
            provider = provider.passing_when_unavailable();
        }
        let hooks = std::slice::from_ref(&provider);
        let mut opened = match open(case, name, vec![text(case)], hooks).await? {
            Ok(opened) => opened,
            Err(ending) => return Ok(ending),
        };
        let fields = Some(&opened.fields);
        let session = &mut opened.session;
        if passes {
            send_and_wait(case, session, fields, &message.sent(), &Map::new()).await?;
            asked_once(&provider, &message, &[message.sent()])?;
            let entry = settled(case, &session.route, &message.marker).await?;
            if !entry.message.to_string().contains(&message.sent()) {
                return Err(
                    "a disallowed answer under pass changed the message: it counts as no answer"
                        .into(),
                );
            }
            check_changed_by(case, &session.route, &message.marker, &[]).await?;
            continue;
        }
        let send_id = case.mint.next("send");
        let sent = message.sent();
        let params = send_helpers::params(case, session, fields, &sent, &send_id, &Map::new());
        let refused = match call(&session.route, ops::SESSION_SEND, params).await? {
            Reply::Error(error) => error.code,
            Reply::Response(body) => {
                let reply = decode("session.send", body)?;
                let route = &session.route;
                let end = wait_run_end(case.subject, route, case.declared, None, &reply).await?;
                let head = head(route).await?;
                let mut error = head.last_run_error.and_then(|error| error.provider_code);
                if error.is_none() && case.declared.contains(&Capability::RunOps) {
                    let result = run_result(route, &end.run_id).await?;
                    error = result.error.map(|error| error.provider_code);
                }
                error.ok_or_else(|| {
                    format!(
                        "a disallowed answer under refuse didn't end run {} with an error",
                        end.run_id
                    )
                })?
            }
        };
        if refused != runner_codes::PRE_USER_UNAVAILABLE {
            return Err(format!(
                "a disallowed answer under refuse gave {refused}, expected {}",
                runner_codes::PRE_USER_UNAVAILABLE
            ));
        }
        asked_once(&provider, &message, &[message.sent()])?;
        if let Ok(requests) = case.subject.raw_model_requests(&session.name).await {
            if !requests.is_empty() {
                return Err("the model was asked although the hook refused the message".into());
            }
        }
    }
    Ok(Ending::Passed)
}

/// A picture between two texts: only the text changes.
async fn picture<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let message = Message::new(case);
    let provider = ScriptedHookProvider::new(case, "hide").hiding_in_messages(&message.key);
    let hooks = std::slice::from_ref(&provider);
    let turns = vec![text(case), text(case)];
    let mut opened = match open(case, name, turns, hooks).await? {
        Ok(opened) => opened,
        Err(ending) => return Ok(ending),
    };
    let fields = Some(&opened.fields);
    let session = &mut opened.session;
    send_and_wait(case, session, fields, &marker(case), &Map::new()).await?;
    let after = format!("and {} again", message.key);
    let texts = [message.sent(), after.clone()];
    let submitted = case
        .subject
        .submit_picture_message(case.handle.inner(), &session.name, &texts, PICTURE)
        .await
        .map_err(|e| format!("submit_picture_message: {e}"))?;
    if !submitted {
        return Ok(Ending::Inapplicable(
            "the adapter can't bring in a message with a picture between two texts \
             (submit_picture_message)"
                .into(),
        ));
    }
    let entry = settled(case, &session.route, &message.marker).await?;
    asked_once(&provider, &message, &texts)?;
    let seen = everywhere(case, case.handle.inner(), session).await?;
    seen.hold_no_piece(&message.key)?;
    check_changed_by(case, &session.route, &message.marker, &[&provider.module]).await?;
    let rows = display_walk(&session.route, None).await?;
    let row = rows
        .iter()
        .find(|row| row.mid == entry.mid)
        .ok_or("no display row shows the message")?;
    let shape: Vec<String> = row
        .row
        .parts
        .iter()
        .map(|part| match part {
            DisplayPart::Text(text) => text.text.clone(),
            DisplayPart::File(file) => json!(file.media)["sha256"]
                .as_str()
                .unwrap_or("a picture without its digest")
                .to_owned(),
            other => format!("{other:?}"),
        })
        .collect();
    let expected = [
        message.hidden(),
        sha256_hex(PICTURE),
        after.replace(&message.key, HIDDEN),
    ];
    if shape != expected {
        return Err(format!(
            "the stored message's parts are {shape:?}, expected {expected:?}: only the texts change"
        ));
    }
    Ok(seen.ending())
}

/// A PNG of one pixel.
const PICTURE: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0,
    0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x56, 0xc7, 0x2f, 0x0d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

/// On `post_tool` the granted provider stands first in the plan and is asked
/// last, so what another provider appended goes through it.
async fn asked_last<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let key = key(case);
    let output = format!("found {key} here\n");
    let hider = ScriptedHookProvider::new(case, "hide");
    let grant = UserGrant::post_tool(hider.module(), vec![SCRIPTED_TOOL.into()]);
    let hider = hider
        .on(Hook::PostTool, vec![Op::Replace], hide(&key))
        .granted(grant);
    let note = format!("a hint about {key}\n");
    let noter = ScriptedHookProvider::new(case, "note").on(
        Hook::PostTool,
        vec![Op::Append],
        HookScript::Append(note.clone()),
    );
    let hooks = [hider, noter];
    let result = tool(case, &output);
    let turns = vec![calling(&result), text(case)];
    let mut opened = match open(case, name, turns, &hooks).await? {
        Ok(opened) => opened,
        Err(ending) => return Ok(ending),
    };
    let fields = Some(&opened.fields);
    let session = &mut opened.session;
    send_and_wait(case, session, fields, &marker(case), &Map::new()).await?;
    let [hider, noter] = &hooks;
    let mut expected = HookedResult::new(ToolResult::new(vec![ContentPart::text(&output)]));
    for provider in [noter, hider] {
        let sent = expected.blocks_for_hook().map_err(|e| e.to_string())?;
        let calls = provider.results_of(&result)?;
        let [call] = calls.as_slice() else {
            return Err(format!(
                "{} was asked {} times about the result, expected once",
                provider.module,
                calls.len()
            ));
        };
        let Subject::PostTool { blocks, .. } = &call.subject else {
            unreachable!("results_of keeps post_tool calls alone");
        };
        if *blocks != sent.blocks {
            return Err(format!(
                "{} got another text than expected: a provider with a grant for the tool is asked \
                 after all others, wherever it stands in the plan",
                provider.module
            ));
        }
        let ops = provider.hooks[0].script.operations(&sent.blocks);
        apply_to_result(&mut expected, &ops.unwrap_or_default()).map_err(|e| e.name())?;
    }
    let seen = everywhere(case, case.handle.inner(), session).await?;
    seen.hold_no_piece(&key)?;
    let id = &result.tool_call_id;
    let stored = stored(case, case.handle.inner(), &session.name, id)
        .await?
        .ok_or("the adapter found no stored result for the call (stored_tool_result)")?;
    let finished = expected.finish();
    check_stored(&stored, &finished.result, finished.cut)?;
    Ok(seen.ending())
}
