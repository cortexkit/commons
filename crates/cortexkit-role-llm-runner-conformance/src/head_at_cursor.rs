//! Read the in-force head fields while a refresh is pending and after it
//! applies, with the next model answer still held back.

use cortexkit_role_llm_runner::{
    baseline::Baseline,
    capabilities as groups, ops,
    reply_method::{ReplyMethod, PLAN_REPLY_METHOD},
    rungs,
};
use serde_json::{json, Map, Value};

use crate::{
    cases::{Case, Ending},
    drive::{call, checked_head, decode, expect_ok, wait_run_end, wait_send_run},
    rich_ui_stamp::{conflicting_stamp, fixture_stamp},
    session_change::{baseline, refresh},
    subject::NO_MODEL_HOLD,
    LlmRunnerSubject, RunnerRoute, Script, ScriptedPart, ScriptedTurn,
};

#[derive(Clone, Copy)]
pub(crate) enum Field {
    ReplyMethod,
    RichUi,
}

pub(crate) fn no_immediate_apply(before: &Baseline) -> Option<&'static str> {
    if !before.declares(groups::session::MID_RUN_APPLY) {
        Some("session does not declare mid_run_apply")
    } else if !before.rungs.as_ref().is_some_and(|rungs| {
        rungs
            .system_text
            .iter()
            .any(|rung| rung == rungs::IMMEDIATELY)
    }) {
        Some("the session offers no immediately rung for system text")
    } else {
        None
    }
}

pub(crate) async fn refresh_while_held<R: RunnerRoute>(
    route: &R,
    replacement: &Map<String, Value>,
    before: &Baseline,
) -> Result<u64, String> {
    let generation = before.accepted_generation + 1;
    expect_ok(
        "session.refresh while the tool call is held",
        refresh(route, replacement, rungs::IMMEDIATELY, generation).await?,
    )?;
    let pending = baseline(route).await?;
    if pending.pending.as_ref().map(|plan| plan.generation) != Some(generation)
        || pending.applied_generation != before.applied_generation
    {
        return Err("the refresh did not stay pending while the tool call was held".into());
    }
    Ok(generation)
}

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    field: Field,
) -> Result<Ending, String> {
    let (session_label, member) = match field {
        Field::ReplyMethod => ("reply-method-mid-run-head", "last_run_reply_method"),
        Field::RichUi => ("rich-ui-mid-run-head", "last_run_rich_ui"),
    };
    let mut first_tool = case.mint.call("head-before-apply");
    first_tool.hold = true;
    let mut second_tool = case.mint.call("head-before-clear");
    second_tool.hold = true;
    let session = case
        .open(
            session_label,
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![
                        case.mint.text("head-initial-value").0,
                        ScriptedPart::ToolCall(first_tool.clone()),
                    ]),
                    ScriptedTurn::new(vec![
                        case.mint.text("head-applied-value").0,
                        ScriptedPart::ToolCall(second_tool.clone()),
                    ]),
                    ScriptedTurn::new(vec![case.mint.text("head-cleared-value").0]),
                ],
            },
        )
        .await?;
    let send_id = case.mint.next("head-at-cursor-send");
    let prompt = "Answer the question";
    let (params, replacement, clear, initial, applied) = match field {
        Field::ReplyMethod => {
            let mut params = case.params(&session, prompt, &send_id, None);
            let Some(plan) = params.get_mut("plan").and_then(Value::as_object_mut) else {
                return Ok(Ending::Inapplicable(
                    "adapter supplies no admission plan".into(),
                ));
            };
            let initial = json!(ReplyMethod::Say);
            let applied = json!(ReplyMethod::Text);
            let mut clear = plan.clone();
            clear.remove(PLAN_REPLY_METHOD);
            let mut replacement = clear.clone();
            replacement.insert(PLAN_REPLY_METHOD.into(), applied.clone());
            plan.insert(PLAN_REPLY_METHOD.into(), initial.clone());
            (params, replacement, clear, initial, applied)
        }
        Field::RichUi => {
            let initial = fixture_stamp();
            let applied = conflicting_stamp();
            let Some(plans) = case
                .subject
                .rich_ui_mid_run_plans(&session.name, &initial, &applied)
                .await
                .map_err(|e| e.to_string())?
            else {
                // The case needs a refresh that applies inside a run. A session says only
                // after its first run whether it can do that.
                let script = Script {
                    turns: vec![ScriptedTurn::new(vec![case.mint.text("head-answer").0])],
                };
                let mut plain = case.open(session_label, script).await?;
                case.run_prompt(&mut plain, prompt).await?;
                if let Some(reason) = no_immediate_apply(&baseline(&plain.route).await?) {
                    return Ok(Ending::Inapplicable(reason.into()));
                }
                return Ok(Ending::Skipped {
                    missing: vec![],
                    reason: "adapter supplies no rich_ui_mid_run_plans fixture".into(),
                });
            };
            let mut fields = plans.initial_send_fields;
            fields.insert("prompt".into(), json!(prompt));
            fields.insert("send_id".into(), json!(send_id));
            (
                Value::Object(fields),
                plans.apply_plan,
                plans.clear_plan,
                json!(initial),
                json!(applied),
            )
        }
    };
    let send = decode(
        "session.send",
        expect_ok(
            "session.send",
            call(&session.route, ops::SESSION_SEND, params).await?,
        )?,
    )?;
    let run_id =
        wait_send_run(case.subject, &session.route, case.declared, &send_id, &send).await?;

    let mut unavailable = None;
    let mut mismatches = Vec::new();
    for (tool, plan, current, next, label) in [
        (first_tool, replacement, &initial, Some(&applied), "apply"),
        (second_tool, clear, &applied, None, "clear"),
    ] {
        case.subject
            .await_tool_call(&tool.arguments)
            .await
            .map_err(|e| e.to_string())?;
        let prepared = async {
            if unavailable.is_some() {
                return Ok(None);
            }
            let before = baseline(&session.route).await?;
            if let Some(reason) = no_immediate_apply(&before) {
                unavailable = Some(Ending::Inapplicable(reason.into()));
                return Ok(None);
            }
            let generation = refresh_while_held(&session.route, &plan, &before).await?;
            mismatches.extend(
                check_head(
                    &session.route,
                    &run_id,
                    member,
                    Some(current),
                    &format!("while {label} is pending"),
                )
                .await
                .err(),
            );
            if let Err(error) = case.subject.hold_next_model_step(&session.name).await {
                if error.message != NO_MODEL_HOLD {
                    return Err(format!("the adapter failed to hold a model step: {error}"));
                }
                // The runner accepted a change inside a run, so the case applies to it. Only the
                // adapter is missing something, and the verdict has to say so.
                unavailable = Some(Ending::Skipped {
                    missing: vec![],
                    reason: format!("adapter supplies no hold_next_model_step: {error}"),
                });
                return Ok(None);
            }
            Ok::<_, String>(Some(generation))
        }
        .await;
        case.subject
            .release_tool_call(&tool.arguments)
            .await
            .map_err(|e| e.to_string())?;
        let Some(generation) = prepared? else {
            continue;
        };

        // The next request can apply the pending plan, but no model answer
        // can reach the runner until the hold is released.
        let observed = async {
            case.subject.await_model_step(&session.name).await.map_err(|e| e.to_string())?;
            if baseline(&session.route).await?.applied_generation == generation {
                mismatches.extend(
                    check_head(&session.route, &run_id, member, next, &format!("after {label} before new words"))
                        .await.err(),
                );
            } else {
                unavailable = Some(Ending::Inapplicable(format!("no mid-run {label} at the held-tool boundary; the adapter did not establish a riding point")));
            }
            Ok::<_, String>(())
        }.await;
        let released = case.subject.release_model_step(&session.name).await;
        observed?;
        released.map_err(|e| e.to_string())?;
    }
    wait_run_end(case.subject, &session.route, case.declared, None, &send).await?;
    if !mismatches.is_empty() {
        return Err(mismatches.join("; "));
    }
    Ok(unavailable.unwrap_or(Ending::Passed))
}

async fn check_head<R: RunnerRoute>(
    route: &R,
    run_id: &str,
    member: &str,
    expected: Option<&Value>,
    when: &str,
) -> Result<(), String> {
    let body = expect_ok(
        "session.head",
        call(route, ops::SESSION_HEAD, json!({})).await?,
    )?;
    let actual = body.get(member).cloned();
    let head = checked_head(body)?;
    if !head
        .last_run_state
        .is_some_and(|last| last.run_id == run_id && last.state == "active")
    {
        return Err(format!(
            "session.head {when} did not name the active run {run_id}"
        ));
    }
    if actual.as_ref() != expected {
        return Err(format!(
            "session.head {when}: {member} was {actual:?}, expected {expected:?}"
        ));
    }
    Ok(())
}
