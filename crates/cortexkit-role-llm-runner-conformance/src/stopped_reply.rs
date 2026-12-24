//! The unfinished reply of a stopped step (llm-runner §6.2, group
//! `stopped_reply`): nothing keeps it and the model isn't told, unless one of
//! its tools had already run.

use cortexkit_role_llm_runner::{ops, read::role, run::RunState};
use serde_json::{json, Map};

use crate::{
    cases::{Case, Ending, Session},
    drive::{call, expect_ok, head, read_all, wait_run_end, wait_send_run},
    post_tool_hooks::surfaces,
    route::RunnerRoute,
    send_helpers::{self, send_and_wait},
    subject::{LlmRunnerSubject, Script, ScriptedPart, ScriptedToolCall, ScriptedTurn},
};

type Check<T = ()> = Result<T, String>;

pub(crate) const PREFIX: &str = "stopped_reply_";

/// One session: a first message whose reply is stopped or finishes, and a
/// second message.
struct Seen<R> {
    session: Session<R>,
    /// Every text of the second message's request that the first one's didn't
    /// have, with the case's own words replaced by neutral ones.
    added: Vec<String>,
    /// The words of the first reply: `[text, end of the text]`.
    words: [String; 2],
}

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    match name.strip_prefix(PREFIX).unwrap_or_default() {
        "dropped" => dropped(case, name).await,
        "tool_ran" => tool_ran(case, name).await,
        _ => Err(format!("unknown case {name}")),
    }
}

fn no_hold(error: impl std::fmt::Display) -> Ending {
    Ending::Inapplicable(format!(
        "the adapter can't hold a model answer in the middle: {error}"
    ))
}

/// Send the first message and, when `stop` is set, cancel its run once
/// `parts` parts of the reply were streamed.
async fn first_reply<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &mut Session<S::Route>,
    prompt: &str,
    parts: usize,
    stop: bool,
) -> Check<Option<Ending>> {
    if !stop {
        send_and_wait(case, session, None, prompt, &Map::new()).await?;
        return Ok(None);
    }
    let name = session.name.clone();
    if let Err(error) = case.subject.hold_next_model_stream(&name, parts).await {
        return Ok(Some(no_hold(error)));
    }
    let reply = send_helpers::send(case, session, None, prompt, &Map::new()).await?;
    let streamed = case.subject.await_model_step(&name).await;
    streamed.map_err(|e| format!("waiting for the streamed parts: {e}"))?;
    let send_id = session.first.as_ref().map_or("", |first| first.0.as_str());
    let route = &session.route;
    let run_id = wait_send_run(case.subject, route, case.declared, send_id, &reply).await?;
    let stopped = call(route, ops::RUN_CANCEL, json!({"run_id": run_id})).await?;
    expect_ok("run.cancel", stopped)?;
    // The rest of the answer goes nowhere, whether or not the runner still
    // listens.
    let _ = case.subject.release_model_step(&name).await;
    wait_run_end(case.subject, route, case.declared, None, &reply).await?;
    let state = head(route)
        .await?
        .last_run_state
        .map_or(String::new(), |last| last.state);
    if RunState::parse(&state) != RunState::Cancelled {
        return Err(format!("the stopped run ended {state}, expected cancelled"));
    }
    Ok(None)
}

async fn two_messages<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    label: &str,
    stop: bool,
) -> Check<Result<Seen<S::Route>, Ending>> {
    let words = [case.mint.next("unfinished"), case.mint.next("rest")];
    let prompts = [case.mint.next("prompt-one"), case.mint.next("prompt-two")];
    let reply = words.iter().cloned().map(ScriptedPart::Text).collect();
    let mut turns = vec![ScriptedTurn::new(reply)];
    turns.push(ScriptedTurn::new(vec![case.mint.text("answer").0]));
    let mut session = case.open(label, Script { turns }).await?;
    if let Some(ending) = first_reply(case, &mut session, &prompts[0], 1, stop).await? {
        return Ok(Err(ending));
    }
    send_and_wait(case, &mut session, None, &prompts[1], &Map::new()).await?;
    let requests = case
        .subject
        .model_requests(&session.name)
        .await
        .map_err(|e| format!("model_requests: {e}"))?;
    let [first, .., last] = requests.as_slice() else {
        return Err(format!(
            "the model got {} requests for two messages",
            requests.len()
        ));
    };
    let mut before = first.rendered.clone();
    let mut added = Vec::new();
    for text in &last.rendered {
        match before.iter().position(|earlier| earlier == text) {
            Some(index) => drop(before.remove(index)),
            None => added.push(
                text.replace(&prompts[1], "<message>")
                    .replace(&words[0], "<reply>")
                    .replace(&words[1], "<rest>"),
            ),
        }
    }
    Ok(Ok(Seen {
        session,
        added,
        words,
    }))
}

/// The unfinished part is nowhere, and the next request is the one of a chat
/// that never had a reply: the texts it adds are those that a finished reply's
/// session adds too, without the reply.
async fn dropped<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let seen = match two_messages(case, name, true).await? {
        Ok(seen) => seen,
        Err(ending) => return Ok(ending),
    };
    let texts = surfaces(case, case.handle.inner(), &seen.session).await?;
    // Live words are gone once their run ended; the replay has no other place
    // for them. The store may hold what a runner needs to count usage, but not
    // the words.
    for (surface, text) in &texts.texts {
        if seen.words.iter().any(|word| text.contains(word.as_str())) {
            return Err(format!(
                "{surface} holds words of the unfinished reply: what a stopped step had streamed \
                 isn't kept"
            ));
        }
    }
    let (_, messages) = read_all(&seen.session.route).await?;
    let replies = messages
        .iter()
        .filter(|message| message.role.as_deref() == Some(role::ASSISTANT))
        .count();
    if replies != 1 {
        return Err(format!(
            "session.read lists {replies} replies, expected only the one to the second message: \
             the stopped step leaves no entry"
        ));
    }
    let control = match two_messages(case, name, false).await? {
        Ok(control) => control,
        Err(ending) => return Ok(ending),
    };
    let expected: Vec<&String> = control
        .added
        .iter()
        .filter(|text| !text.contains("<reply>") && !text.contains("<rest>"))
        .collect();
    if !seen.added.iter().any(|text| text.contains("<message>")) {
        return Err("the second request doesn't carry the second message".into());
    }
    if seen.added.iter().collect::<Vec<_>>() != expected {
        return Err(format!(
            "after a stop the next request adds {:?}, but without one it adds {expected:?} beside \
             the reply: the model isn't told that a person stopped it",
            seen.added
        ));
    }
    Ok(texts.ending())
}

/// A reply whose tool ran while it was arriving stays with the call and its
/// result; otherwise it goes like any other, and its tool never runs.
async fn tool_ran<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let word = case.mint.next("unfinished");
    let mut tool: ScriptedToolCall = case.mint.call(&case.mint.next("streamed-call"));
    let result = case.mint.next("streamed-result");
    tool.result = json!(result);
    let turns = vec![
        ScriptedTurn::new(vec![
            ScriptedPart::Text(word.clone()),
            ScriptedPart::ToolCall(tool.clone()),
            case.mint.text("rest").0,
        ]),
        ScriptedTurn::new(vec![case.mint.text("answer").0]),
    ];
    let mut session = case.open(name, Script { turns }).await?;
    let prompt = case.mint.next("prompt-one");
    if let Some(ending) = first_reply(case, &mut session, &prompt, 2, true).await? {
        return Ok(ending);
    }
    let times = case.subject.tool_invocations(&tool.arguments).await;
    let ran = times > 0;
    let prompt = case.mint.next("prompt-two");
    send_and_wait(case, &mut session, None, &prompt, &Map::new()).await?;
    let (_, messages) = read_all(&session.route).await?;
    let requests = case
        .subject
        .raw_model_requests(&session.name)
        .await
        .map_err(|e| format!("raw_model_requests: {e}"))?;
    let last = requests.last().ok_or("the model got no request")?;
    let last = String::from_utf8_lossy(&last.body);
    let id = &tool.tool_call_id;
    let kept = |what: &str| {
        let read = messages
            .iter()
            .any(|m| m.message.to_string().contains(what));
        (read, last.contains(what))
    };
    for (what, value) in [("text", &word), ("call", id), ("result", &result)] {
        let (read, sent) = kept(value);
        if (read, sent) == (ran, ran) {
            continue;
        }
        return Err(if ran {
            format!(
                "the tool of the stopped reply had run, but the reply's {what} is {} session.read \
                 and {} the next request: the model has to know what was done",
                if read { "in" } else { "missing from" },
                if sent { "in" } else { "missing from" }
            )
        } else {
            format!("the {what} of a stopped reply whose tool never ran was kept")
        });
    }
    if case.subject.tool_invocations(&tool.arguments).await != times {
        return Err("the tool of the stopped reply ran after the stop".into());
    }
    Ok(if ran {
        Ending::Passed
    } else {
        Ending::PassedWithInapplicableRule(
            "the runner starts no tool while the reply is still arriving, so there was no reply to \
             keep"
                .into(),
        )
    })
}

#[cfg(test)]
mod tests;
