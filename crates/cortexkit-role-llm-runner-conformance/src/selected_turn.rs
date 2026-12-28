//! Cases for sending a proved undelivered message on the selected model.

use cortexkit_role_llm_runner::{
    capabilities, errors,
    head_selection::PlanModel,
    ops,
    promote::{PromoteReason, PromoteReply},
    send::{states, DeliveredAs, SendReply, REASON_SELECTION_CHANGED},
};
use serde_json::{json, Value};

use crate::{
    cases::{Case, Ending},
    drive::{decode, expect_code, expect_error, expect_ok, send_params},
    route::RunnerRoute,
    LlmRunnerSubject, Script, ScriptedPart, ScriptedTurn,
};

pub(crate) const MODE: &str = "selected_turn_is_not_queue";
pub(crate) const NO_PROOF: &str = "selected_turn_requires_old_send_proof";
pub(crate) const FINISHED: &str = "selected_turn_finished_error_is_not_proof";
pub(crate) const OTHER_SESSION: &str = "selected_turn_rejects_another_sessions_send";
pub(crate) const OTHER_SENDER: &str = "selected_turn_rejects_another_senders_send";
pub(crate) const SELF_ID: &str = "selected_turn_cannot_replace_itself";
pub(crate) const ID_FIRST: &str = "selected_turn_repeats_before_checking_choice";
pub(crate) const ONCE: &str = "selected_turn_repeat_starts_only_one_turn";
pub(crate) const CONTENT_REUSE: &str = "selected_turn_id_binds_content";
pub(crate) const MODEL_REUSE: &str = "selected_turn_id_binds_model";
pub(crate) const REPLACES_REUSE: &str = "selected_turn_id_binds_replaces";
pub(crate) const PROVIDER_MISMATCH: &str = "selected_turn_checks_provider";
pub(crate) const MODEL_MISMATCH: &str = "selected_turn_checks_model";
pub(crate) const VARIANT_MISMATCH: &str = "selected_turn_checks_variant";
pub(crate) const TIER_MISMATCH: &str = "selected_turn_checks_tier";
pub(crate) const NO_WRITE: &str = "selected_turn_refusal_writes_nothing";
pub(crate) const AT_START: &str = "selected_turn_rechecks_choice_at_start";
pub(crate) const OWN_TURN: &str = "selected_turn_never_joins_the_running_turn";
pub(crate) const NO_PROMOTE: &str = "selected_turn_refuses_promotion";
pub(crate) const NO_FALLBACK: &str = "selected_turn_never_uses_a_fallback_model";
pub(crate) const QUEUED_PROOF: &str = "selected_turn_accepts_proven_queued_refusal";

/// Old-send facts the fixture installs before the real `session.send` call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SelectedTurnOldSend {
    Missing,
    NotDelivered,
    QueuedRefusal,
    FinishedError,
    OtherSession,
    OtherSender,
}

/// Controls the case uses at deterministic boundaries of the script.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SelectedTurnStage {
    /// Switch the session's durable selection to a different model.
    ChangeChoice,
    /// Refuse new admissions on the chosen model; another model could run.
    RefuseSelectedModel,
    /// Wait until the released script has no runnable work left, including
    /// work queued by a duplicate or fallback. Use a final account refusal.
    Settle,
}

/// The fixture's initial, available choice, at Standard. Model observations
/// include rendered prompt text, so the case can identify the selected send.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct SelectedTurnFixture {
    pub selected: PlanModel,
}

impl SelectedTurnFixture {
    pub fn new(selected: PlanModel) -> Self {
        Self { selected }
    }
}

fn request(prompt: &str, send_id: &str, model: &PlanModel, replaces: &str) -> Value {
    let mut params = json!({
        "prompt": prompt, "send_id": send_id, "delivery": "selected_turn",
        "model": {"provider": model.provider, "model": model.model},
        "replaces": {"send_id": replaces},
    });
    if let Some(variant) = &model.variant {
        params["model"]["variant"] = json!(variant);
    }
    if let Some(tier) = model.service_tier {
        params["service_tier"] = json!(tier);
    }
    params
}

async fn send(route: &impl RunnerRoute, params: &Value) -> Result<SendReply, String> {
    let reply = route
        .request(ops::SESSION_SEND, params.clone())
        .await
        .map_err(|e| e.message)?;
    decode(
        "selected_turn send",
        expect_ok("selected_turn send", reply)?,
    )
}

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String> {
    if !case
        .checked_describe()
        .await?
        .declares(capabilities::SELECTED_TURN)
    {
        return Ok(Ending::Inapplicable(
            "runner does not declare selected_turn".into(),
        ));
    }
    let held = matches!(name, AT_START | OWN_TURN | NO_PROMOTE | NO_FALLBACK);
    let text = || ScriptedTurn::new(vec![ScriptedPart::Text("answer".into())]);
    let mut turns = vec![text(); 4];
    if matches!(name, OWN_TURN | NO_PROMOTE) {
        turns[0] = ScriptedTurn::new(vec![ScriptedPart::ToolCall(case.mint.call("lead-tool"))]);
    }
    let session = case.open(name, Script { turns }).await?;
    let route = &session.route;
    let id = case.mint.next("successor");
    let old = if name == SELF_ID {
        id.clone()
    } else {
        case.mint.next("original")
    };
    let record = match name {
        NO_PROOF | SELF_ID => SelectedTurnOldSend::Missing,
        FINISHED => SelectedTurnOldSend::FinishedError,
        OTHER_SESSION => SelectedTurnOldSend::OtherSession,
        OTHER_SENDER => SelectedTurnOldSend::OtherSender,
        QUEUED_PROOF => SelectedTurnOldSend::QueuedRefusal,
        _ => SelectedTurnOldSend::NotDelivered,
    };
    let subject = case.subject;
    let scope = session.name.as_str();
    let Some(fixture) = subject
        .selected_turn_fixture(scope, &old, record)
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(Ending::Inapplicable(
            "adapter supplies no selected-turn fixture".into(),
        ));
    };
    let prompt = case.mint.next("selected-prompt");
    let params = request(&prompt, &id, &fixture.selected, &old);
    match name {
        MODE => {
            let mut bad = params.clone();
            bad.as_object_mut()
                .ok_or("expected params object")?
                .remove("replaces");
            expect_refusal(
                route,
                bad,
                errors::INVALID_PARAMS,
                Some(("field", "replaces")),
            )
            .await?;
            subject
                .stage_selected_turn(scope, SelectedTurnStage::ChangeChoice)
                .await
                .map_err(|e| e.to_string())?;
            expect_refusal(route, params, errors::SELECTION_CHANGED, None).await?;
            expect_no_write(subject, scope, &id).await?;
        }
        NO_PROOF | FINISHED | OTHER_SESSION | OTHER_SENDER | SELF_ID => {
            expect_refusal(
                route,
                params,
                errors::REPLACED_SEND_UNPROVEN,
                Some(("send_id", &old)),
            )
            .await?;
            expect_no_write(subject, scope, &id).await?;
        }
        PROVIDER_MISMATCH | MODEL_MISMATCH | VARIANT_MISMATCH | TIER_MISMATCH | NO_WRITE => {
            let mut bad = params.clone();
            match name {
                PROVIDER_MISMATCH => {
                    bad["model"]["provider"] = json!(case.mint.next("other-provider"))
                }
                MODEL_MISMATCH | NO_WRITE => {
                    bad["model"]["model"] = json!(case.mint.next("other-model"))
                }
                VARIANT_MISMATCH if fixture.selected.variant.is_some() => {
                    bad["model"]
                        .as_object_mut()
                        .ok_or("expected model object")?
                        .remove("variant");
                }
                VARIANT_MISMATCH => {
                    bad["model"]["variant"] = json!(case.mint.next("other-variant"))
                }
                TIER_MISMATCH => bad["service_tier"] = json!("fast"),
                _ => unreachable!(),
            }
            expect_refusal(route, bad, errors::SELECTION_CHANGED, None).await?;
            expect_no_write(subject, scope, &id).await?;
            if name == NO_WRITE {
                send(route, &params).await?;
                settle_and_observe(case, scope, &prompt, &fixture.selected, 1).await?;
            }
        }
        CONTENT_REUSE | MODEL_REUSE | REPLACES_REUSE => {
            send(route, &params).await?;
            let mut bad = params;
            match name {
                CONTENT_REUSE => bad["prompt"] = json!(case.mint.next("another-prompt")),
                MODEL_REUSE => bad["model"]["model"] = json!(case.mint.next("another-model")),
                REPLACES_REUSE => {
                    bad["replaces"]["send_id"] = json!(case.mint.next("another-original"))
                }
                _ => unreachable!(),
            }
            expect_refusal(route, bad, errors::SEND_ID_REUSE, None).await?;
        }
        ID_FIRST => {
            send(route, &params).await?;
            settle_and_observe(case, scope, &prompt, &fixture.selected, 1).await?;
            let current = send(route, &params).await?;
            subject
                .stage_selected_turn(scope, SelectedTurnStage::ChangeChoice)
                .await
                .map_err(|e| e.to_string())?;
            let repeat = send(route, &params).await?;
            if repeat != current {
                return Err(format!(
                    "repeat changed its settled receipt: {repeat:?} versus {current:?}"
                ));
            }
        }
        ONCE => {
            let (one, two) =
                futures_util::future::join(send(route, &params), send(route, &params)).await;
            one?;
            two?;
            settle_and_observe(case, scope, &prompt, &fixture.selected, 1).await?;
        }
        QUEUED_PROOF => {
            send(route, &params).await?;
            settle_and_observe(case, scope, &prompt, &fixture.selected, 1).await?;
        }
        _ if held => {
            let lead_id = case.mint.next("lead");
            let lead_prompt = case.mint.next("lead-prompt");
            let lead = send_params(subject, scope, false, &lead_prompt, &lead_id, Some("queue"));
            subject
                .hold_next_model_step(scope)
                .await
                .map_err(|e| e.to_string())?;
            let lead = send(route, &lead).await?;
            subject
                .await_model_step(scope)
                .await
                .map_err(|e| e.to_string())?;
            if !subject
                .model_requests(scope)
                .await
                .map_err(|e| e.to_string())?
                .iter()
                .any(|request| {
                    request
                        .rendered
                        .iter()
                        .any(|text| text.contains(&lead_prompt))
                })
            {
                return Err("fixture did not observe the held turn's prompt".into());
            }
            let pending = send(route, &params).await?;
            if pending.state != states::PENDING {
                return Err(format!("selected turn did not wait: {pending:?}"));
            }
            match name {
                AT_START => subject
                    .stage_selected_turn(scope, SelectedTurnStage::ChangeChoice)
                    .await
                    .map_err(|e| e.to_string())?,
                NO_FALLBACK => subject
                    .stage_selected_turn(scope, SelectedTurnStage::RefuseSelectedModel)
                    .await
                    .map_err(|e| e.to_string())?,
                NO_PROMOTE => {
                    let reply = route
                        .request(
                            ops::SESSION_PROMOTE,
                            json!({"send_id": id, "request_id": case.mint.next("promote")}),
                        )
                        .await
                        .map_err(|e| e.message)?;
                    let reply: PromoteReply =
                        decode("session.promote", expect_ok("session.promote", reply)?)?;
                    if reply
                        != (PromoteReply::NotPromoted {
                            reason: PromoteReason::SelectedTurn,
                        })
                    {
                        return Err(format!("selected turn was not left queued: {reply:?}"));
                    }
                }
                _ => {}
            }
            subject
                .release_model_step(scope)
                .await
                .map_err(|e| e.to_string())?;
            let dispatches = usize::from(matches!(name, OWN_TURN | NO_PROMOTE));
            settle_and_observe(case, scope, &prompt, &fixture.selected, dispatches).await?;
            if name != NO_FALLBACK {
                let receipt = send(route, &params).await?;
                if name == AT_START {
                    if receipt.state != states::NOT_DELIVERED
                        || receipt.reason.as_deref() != Some(REASON_SELECTION_CHANGED)
                        || receipt.delivered.is_some()
                    {
                        return Err(format!(
                            "changed choice did not end the send without delivery: {receipt:?}"
                        ));
                    }
                } else if receipt.delivered.as_ref().is_none_or(|delivered| {
                    delivered.r#as() != DeliveredAs::Turn
                        || delivered.r#ref.is_none()
                        || delivered.r#ref == lead.run_id
                }) {
                    return Err(format!(
                        "selected send did not start a separate turn: {receipt:?}"
                    ));
                }
            }
        }
        _ => return Err(format!("unknown selected-turn case {name}")),
    }
    Ok(Ending::Passed)
}

async fn expect_no_write<S: LlmRunnerSubject>(
    subject: &S,
    session: &str,
    send_id: &str,
) -> Result<(), String> {
    if subject
        .selected_turn_wrote_send(session, send_id)
        .await
        .map_err(|e| e.to_string())?
    {
        return Err("a refusal wrote under the new send ID".into());
    }
    Ok(())
}

async fn expect_refusal(
    route: &impl RunnerRoute,
    params: Value,
    code: &str,
    detail: Option<(&str, &str)>,
) -> Result<(), String> {
    let reply = route
        .request(ops::SESSION_SEND, params)
        .await
        .map_err(|e| e.message)?;
    let error = expect_error("selected_turn send", reply)?;
    expect_code("selected_turn send", &error, code)?;
    if let Some((field, value)) = detail {
        if error
            .detail
            .as_ref()
            .and_then(|d| d.get(field))
            .and_then(Value::as_str)
            != Some(value)
        {
            return Err(format!(
                "expected {code} with {field}: {value:?}, got {:?}",
                error.detail
            ));
        }
    }
    Ok(())
}

async fn settle_and_observe<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &str,
    prompt: &str,
    selected: &PlanModel,
    count: usize,
) -> Result<(), String> {
    case.subject
        .stage_selected_turn(session, SelectedTurnStage::Settle)
        .await
        .map_err(|e| e.to_string())?;
    let observed = case
        .subject
        .model_requests(session)
        .await
        .map_err(|e| e.to_string())?;
    let carried: Vec<_> = observed
        .iter()
        .filter(|request| request.rendered.iter().any(|text| text.contains(prompt)))
        .collect();
    if carried.len() != count {
        return Err(format!("expected {count} model request(s) carrying the selected send, observed {}: {observed:?}", carried.len()));
    }
    for request in carried {
        if request.model.as_ref().is_none_or(|model| {
            model.provider != selected.provider
                || model.model != selected.model
                || model.variant != selected.variant
        }) || request
            .service_tier_applied
            .as_deref()
            .unwrap_or("standard")
            != selected.service_tier.unwrap_or_default().as_str()
        {
            return Err(format!(
                "selected send used the wrong model or tier: {request:?}"
            ));
        }
    }
    Ok(())
}
