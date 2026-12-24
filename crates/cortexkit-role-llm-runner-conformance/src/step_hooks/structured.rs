//! A result's structured data goes to a hook that asked for it (llm-runner
//! §11.3.1, group `hook_structured`), and only an object can take its place.

use cortexkit_role_step_transform_provider::answer::Operation;

use super::*;
use crate::{
    post_tool_hooks::{check_no_stored_program_data, key, stored},
    send_helpers::send_and_wait,
    subject::{ScriptedToolOutcome, StoredToolResult},
};

pub(super) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    match name.strip_prefix(STRUCTURED).unwrap_or_default() {
        "replaced" => replaced(case, name).await,
        "not_asked_for" => not_asked_for(case, name).await,
        "array_refused" => refused(case, name, json!(["another", "shape"])).await,
        "null_refused" => refused(case, name, Value::Null).await,
        _ => Err(format!("unknown case {name}")),
    }
}

/// One finished run whose tool answered text and data.
struct Seen<R> {
    session: Session<R>,
    /// The one `post_tool` request, as the runner sent it.
    request: Value,
    stored: StoredToolResult,
}

async fn hooked<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
    provider: &ScriptedHookProvider,
    text_part: &str,
    data: &Value,
) -> Check<Result<Seen<S::Route>, Ending>> {
    let body = json!({"content": [{"type": "text", "text": text_part}], "structuredContent": data});
    let mut result = tool(case, "");
    result.result = body.clone();
    let turns = vec![calling(&result), text(case)];
    let hooks = std::slice::from_ref(provider);
    let mut opened = match open(case, name, turns, hooks).await? {
        Ok(opened) => opened,
        Err(ending) => return Ok(Err(ending)),
    };
    let session = &mut opened.session;
    let outcome = ScriptedToolOutcome::ToolResultV1 { body };
    if let Err(error) = case
        .subject
        .set_scripted_tool_outcome(&session.name, &result.arguments, outcome)
        .await
    {
        return Ok(Err(Ending::Inapplicable(format!(
            "the adapter can't script an answer with structured data: {error}"
        ))));
    }
    let fields = Some(&opened.fields);
    send_and_wait(case, session, fields, &marker(case), &Map::new()).await?;
    provider.results_of(&result)?;
    let requests = provider.requests.lock().unwrap().clone();
    let [request] = requests.as_slice() else {
        return Err(format!(
            "the hook was asked {} times about one result",
            requests.len()
        ));
    };
    let id = &result.tool_call_id;
    let stored = stored(case, case.handle.inner(), &session.name, id)
        .await?
        .ok_or("the adapter found no stored result for the call (stored_tool_result)")?;
    Ok(Ok(Seen {
        session: opened.session,
        request: request.clone(),
        stored,
    }))
}

/// No model request holds the data's own word.
async fn model_has_no<S: LlmRunnerSubject>(case: &Case<'_, S>, session: &str, word: &str) -> Check {
    let Ok(requests) = case.subject.raw_model_requests(session).await else {
        return Ok(());
    };
    let holds = |body: &[u8]| String::from_utf8_lossy(body).contains(word);
    if requests.iter().any(|request| holds(&request.body)) {
        return Err(
            "a model request holds the structured data, which is for programs alone".into(),
        );
    }
    Ok(())
}

fn check_hook_data(request: &Value, data: &Value) -> Check {
    if request["structured"] != *data || request.get("structured_omitted").is_some() {
        return Err(format!(
            "a hook with reads_structured got the structured data {}, expected all of it",
            if request.get("structured").is_some() {
                "changed"
            } else {
                "not at all"
            }
        ));
    }
    Ok(())
}

async fn replaced<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let key = key(case);
    let word = case.mint.next("for-programs");
    let data = json!({"token": key, "word": word});
    let hidden = json!({"token": "[hidden]", "word": word});
    let provider = ScriptedHookProvider::new(case, "hide");
    let grant = UserGrant::post_tool(provider.module(), vec![SCRIPTED_TOOL.into()]);
    let answer = HookScript::Operations(vec![
        Operation::Replace {
            block: 0,
            value: "token = [hidden]".into(),
            note: None,
        },
        Operation::ReplaceStructured {
            value: Some(hidden.clone()),
            note: None,
        },
    ]);
    let provider = provider
        .on(
            Hook::PostTool,
            vec![Op::Replace, Op::ReplaceStructured],
            answer,
        )
        .reading_data()
        .granted(grant);
    let sent = format!("token = {key}");
    let seen = match hooked(case, name, &provider, &sent, &data).await? {
        Ok(seen) => seen,
        Err(ending) => return Ok(ending),
    };
    check_hook_data(&seen.request, &data)?;
    if !case.subject.keeps_program_data() {
        check_no_stored_program_data(&seen.stored)?;
    } else if seen.stored.structured_content.as_ref() != Some(&hidden) {
        return Err("the data that is stored for programs isn't what the hook made of it".into());
    }
    if seen.stored.text != "token = [hidden]" {
        return Err("the stored text isn't what the hook made of it".into());
    }
    let surfaces = everywhere(case, case.handle.inner(), &seen.session).await?;
    surfaces.hold_no_piece(&key)?;
    model_has_no(case, &seen.session.name, &word).await?;
    Ok(surfaces.ending())
}

async fn not_asked_for<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let word = case.mint.next("for-programs");
    let data = json!({"word": word});
    let provider =
        ScriptedHookProvider::new(case, "reader").on(Hook::PostTool, Vec::new(), HookScript::Pass);
    let seen = match hooked(case, name, &provider, "found it", &data).await? {
        Ok(seen) => seen,
        Err(ending) => return Ok(ending),
    };
    for member in ["structured", "structured_omitted"] {
        if seen.request.get(member).is_some() {
            return Err(format!(
                "a hook without reads_structured got {member}: the data goes only to one that \
                 asked for it"
            ));
        }
    }
    if !case.subject.keeps_program_data() {
        check_no_stored_program_data(&seen.stored)?;
        if seen.stored.text != "found it" {
            return Err("the stored text changed although no hook changed the result".into());
        }
    } else if seen.stored.structured_content.as_ref() != Some(&data) {
        return Err(
            "the tool's structured data changed although no hook changed the result".into(),
        );
    }
    model_has_no(case, &seen.session.name, &word).await?;
    Ok(Ending::Passed)
}

/// `value` isn't an object: the whole answer is disallowed, and the hook counts
/// as unavailable under `pass`.
async fn refused<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
    value: Value,
) -> Check<Ending> {
    let word = case.mint.next("for-programs");
    let data = json!({"word": word});
    let provider = ScriptedHookProvider::new(case, "shape");
    let grant = UserGrant::post_tool(provider.module(), vec![SCRIPTED_TOOL.into()]);
    let answer = HookScript::Operations(vec![
        Operation::Append {
            block: 0,
            text: " and more".into(),
            note: None,
        },
        Operation::ReplaceStructured {
            value: Some(value.clone()),
            note: None,
        },
    ]);
    let provider = provider
        .on(
            Hook::PostTool,
            vec![Op::Append, Op::ReplaceStructured],
            answer,
        )
        .reading_data()
        .granted(grant)
        .passing_when_unavailable();
    let seen = match hooked(case, name, &provider, "found it", &data).await? {
        Ok(seen) => seen,
        Err(ending) => return Ok(ending),
    };
    check_hook_data(&seen.request, &data)?;
    let keeps_program_data = case.subject.keeps_program_data();
    if !keeps_program_data {
        check_no_stored_program_data(&seen.stored)?;
    }
    if seen.stored.text != "found it"
        || (keeps_program_data && seen.stored.structured_content.as_ref() != Some(&data))
    {
        return Err(format!(
            "a replace_structured with {value} changed the stored result: only an object can take \
             the data's place, and a disallowed answer changes nothing"
        ));
    }
    model_has_no(case, &seen.session.name, &word).await?;
    Ok(Ending::Passed)
}
