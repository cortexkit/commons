//! Change the session's selection through its route while the scripted model
//! and router expose independent observations of the running turn.

mod boundary;

use cortexkit_role_llm_runner::{
    capabilities as groups,
    head_selection::{ModelChangeCosts, ModelChangeCostsRequest, ModelFrom, PlanModel},
    live::LiveEvent,
    ops,
    plan_notes::NOTES_UNTIL_REBUILD,
    run::RunStatus,
    rungs,
    send::SendReply,
    session_change::{RefreshReply, RefreshRequest},
    subscribe::SubscribeFrom,
};
use serde_json::{json, Map, Value};

use crate::{
    cases::{Case, Ending, Session},
    display::display_walk,
    drive::{call, decode, expect_ok, head, wait_run_end, wait_send_run},
    live::stream,
    session_change::baseline,
    subject::{
        LlmRunnerSubject, ModelRequestObservation, Script, ScriptedPart, ScriptedTurn,
        NO_MODEL_HOLD,
    },
    RunnerRoute,
};

pub(crate) use boundary::restart;

/// Distinct selections served by the scripted model on one test session.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct MidRunModelFixture {
    pub initial: PlanModel,
    pub selected: PlanModel,
    pub alternate: PlanModel,
    /// Send parameters that explicitly select `initial`, if the adapter can
    /// arrange this through a model parameter or a real route choice.
    pub explicit_selection: Option<Map<String, Value>>,
}

impl MidRunModelFixture {
    pub fn new(initial: PlanModel, selected: PlanModel, alternate: PlanModel) -> Self {
        Self {
            initial,
            selected,
            alternate,
            explicit_selection: None,
        }
    }

    pub fn with_explicit_selection(mut self, params: Map<String, Value>) -> Self {
        self.explicit_selection = Some(params);
        self
    }
}

/// Controls the next interaction with the named model, without altering the
/// runner's session or its management answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MidRunModelStage {
    /// Make a run wait for its account before its first request, without
    /// parking the send before it can have a run.
    WaitForAccount,
    /// Refuse the next admission without asking the model.
    RefuseAdmission,
    /// Hold the router's next admission answer until `ReleaseAdmission`.
    HoldAdmission,
    /// Release a held admission with a yes.
    ReleaseAdmission,
    /// Refuse a request after admission started, proving no work or charge.
    RefuseUnchargedRequest,
    /// Lose the outcome once the model has received the request.
    LoseRequestOutcome,
    /// Stop at the durable selection, before sending the model request.
    StopBeforeRequest,
    /// Wait for that stop to finish before reopening the same state root.
    AwaitStop,
}

/// A request received by the router or the model, not an intention recorded
/// in runner state. Admission IDs correlate the two destinations.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MidRunModelIngress {
    /// The account question, including the `card` value sent to the router.
    #[non_exhaustive]
    Admission {
        run_id: String,
        admission_id: String,
        model: PlanModel,
        card: Option<String>,
    },
    #[non_exhaustive]
    RunFinished {
        run_id: String,
        admission_id: String,
    },
    #[non_exhaustive]
    AccountRelease {
        run_id: String,
        admission_id: String,
    },
    #[non_exhaustive]
    ModelRequest {
        run_id: String,
        admission_id: String,
        model: PlanModel,
    },
}

impl MidRunModelIngress {
    pub fn admission(
        run_id: impl Into<String>,
        admission_id: impl Into<String>,
        model: PlanModel,
        card: Option<String>,
    ) -> Self {
        Self::Admission {
            run_id: run_id.into(),
            admission_id: admission_id.into(),
            model,
            card,
        }
    }

    pub fn run_finished(run_id: impl Into<String>, admission_id: impl Into<String>) -> Self {
        Self::RunFinished {
            run_id: run_id.into(),
            admission_id: admission_id.into(),
        }
    }

    pub fn account_release(run_id: impl Into<String>, admission_id: impl Into<String>) -> Self {
        Self::AccountRelease {
            run_id: run_id.into(),
            admission_id: admission_id.into(),
        }
    }

    pub fn model_request(
        run_id: impl Into<String>,
        admission_id: impl Into<String>,
        model: PlanModel,
    ) -> Self {
        Self::ModelRequest {
            run_id: run_id.into(),
            admission_id: admission_id.into(),
            model,
        }
    }
}

pub(crate) const NEXT_STEP: &str = "mid_run_model_answers_on_the_next_step";
pub(crate) const NEXT_RUN: &str = "mid_run_model_answers_after_the_turn";
pub(crate) const OLD_BASIS: &str = "mid_run_model_old_costs_defer_until_after_the_turn";
pub(crate) const NO_BASIS: &str = "mid_run_model_missing_basis_defers_until_after_the_turn";
pub(crate) const MIND_CHANGED: &str = "mid_run_model_changes_mind_without_changing_the_plan";
pub(crate) const REFRESH_PRESERVES: &str = "mid_run_model_another_refresh_keeps_the_waiting_moment";
pub(crate) const TAKE_BACK: &str = "mid_run_model_taking_back_a_choice_keeps_the_old_model";
pub(crate) const PLAN_WAITS: &str = "mid_run_model_old_model_never_sees_the_waiting_plan";
pub(crate) const REFUSED: &str = "mid_run_model_refusal_explains_why_and_the_turn_continues";
pub(crate) const WAIT_RESUMES: &str = "mid_run_model_waiting_run_starts_with_the_new_model";
pub(crate) const WAIT_STAYS: &str = "mid_run_model_waiting_run_stays_waiting_if_the_change_fails";
pub(crate) const UNKNOWN: &str = "mid_run_model_unknown_outcome_never_retries_on_the_old_model";
pub(crate) const RESTART: &str = "mid_run_model_restart_keeps_the_durable_choice";
pub(crate) const OVERTAKEN: &str = "mid_run_model_a_newer_choice_overtakes_the_account_question";
pub(crate) const FREE: &str = "mid_run_model_no_cost_means_no_question";
pub(crate) const FIXED: &str = "mid_run_model_a_send_that_named_its_model_keeps_it";
pub(crate) const ROWS: &str = "mid_run_model_each_assistant_row_names_its_own_model";

type Check<T = ()> = Result<T, String>;

fn skipped(why: &str) -> Ending {
    Ending::Inapplicable(why.into())
}

async fn wire<R: RunnerRoute, T: serde::de::DeserializeOwned>(
    route: &R,
    op: &str,
    body: Value,
) -> Check<T> {
    decode(op, expect_ok(op, call(route, op, body).await?)?)
}

async fn costs<R: RunnerRoute>(route: &R, choice: &PlanModel) -> Check<ModelChangeCosts> {
    let reply: ModelChangeCosts = wire(
        route,
        ops::SESSION_MODEL_CHANGE_COSTS,
        json!(ModelChangeCostsRequest::new(choice.clone())),
    )
    .await?;
    if !reply.ask_consistent() || &reply.model != choice {
        return Err(format!(
            "costs did not describe the requested selection or are inconsistent: {reply:?}"
        ));
    }
    Ok(reply)
}

async fn status<R: RunnerRoute>(route: &R, run: &str) -> Check<RunStatus> {
    wire(route, ops::RUN_STATUS, json!({"run_id": run})).await
}

async fn refresh<R: RunnerRoute>(
    route: &R,
    request: &Value,
    want: Option<ModelFrom>,
) -> Check<RefreshReply> {
    let reply: RefreshReply = wire(route, ops::SESSION_REFRESH, request.clone()).await?;
    if !reply.run_in_progress
        || reply.model_from != want
        || json!(reply.accepted_generation) != request["generation"]
    {
        return Err(format!(
            "refresh did not report the accepted generation and moment {want:?}: {reply:?}"
        ));
    }
    Ok(reply)
}

fn choice(
    plan: &Map<String, Value>,
    selection: &PlanModel,
    generation: u64,
    from: Option<ModelFrom>,
    basis: Option<&str>,
) -> Value {
    let mut plan = plan.clone();
    plan.insert("model".into(), json!(selection));
    let mut request = RefreshRequest::new(plan, rungs::IMMEDIATELY, generation);
    request.model_from = from;
    request.model_basis = basis.map(str::to_owned);
    json!(request)
}

fn session_follows(baseline: &cortexkit_role_llm_runner::baseline::Baseline) -> bool {
    baseline
        .session_capabilities
        .get(groups::session::MID_RUN_MODEL)
        == Some(&Value::Bool(true))
}

async fn held<S: LlmRunnerSubject>(case: &Case<'_, S>, session: &str) -> Check<bool> {
    match case.subject.hold_next_model_step(session).await {
        Ok(()) => Ok(true),
        Err(error) if error.to_string() == NO_MODEL_HOLD => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}

async fn wait_model<S: LlmRunnerSubject>(case: &Case<'_, S>, session: &str) -> Check {
    case.subject
        .await_model_step(session)
        .await
        .map_err(|error| error.to_string())
}

async fn release<S: LlmRunnerSubject>(case: &Case<'_, S>, session: &str) -> Check {
    case.subject
        .release_model_step(session)
        .await
        .map_err(|error| error.to_string())
}

async fn send<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &mut Session<S::Route>,
    mut body: Value,
) -> Check<SendReply> {
    let id = case.mint.next("send");
    let prompt = "answer the question";
    let mut params = case.params(session, prompt, &id, None);
    params
        .as_object_mut()
        .expect("send params are an object")
        .append(body.as_object_mut().expect("extra params are an object"));
    let reply = wire(&session.route, ops::SESSION_SEND, params).await?;
    session.first.get_or_insert((id, prompt.into()));
    Ok(reply)
}

async fn run_id<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    sent: &SendReply,
) -> Check<String> {
    if let Some(run) = &sent.run_id {
        return Ok(run.clone());
    }
    if let Some(run) = head(&session.route).await?.last_run_state {
        return Ok(run.run_id);
    }
    let (send_id, _) = session
        .first
        .as_ref()
        .ok_or("the case has not sent anything")?;
    wait_send_run(case.subject, &session.route, case.declared, send_id, sent).await
}

async fn requests<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &str,
) -> Check<Vec<ModelRequestObservation>> {
    case.subject
        .model_requests(session)
        .await
        .map_err(|e| e.to_string())
}

fn request_models(observed: &[ModelRequestObservation], expected: &[&PlanModel]) -> Check {
    let seen: Vec<_> = observed
        .iter()
        .map(|request| {
            request
                .model
                .as_ref()
                .map(|m| (&m.provider, &m.model, &m.variant))
        })
        .collect();
    let want: Vec<_> = expected
        .iter()
        .map(|m| Some((&m.provider, &m.model, &m.variant)))
        .collect();
    if seen != want {
        return Err(format!(
            "the model requests reached {seen:?}, expected {want:?}"
        ));
    }
    Ok(())
}

/// A row may have the provider before the model's id.
fn row_names(row: Option<&str>, model: &PlanModel) -> bool {
    row.is_some_and(|row| {
        row == model.model
            || row
                .split_once('/')
                .is_some_and(|(provider, id)| provider == model.provider && id == model.model)
    })
}

async fn model_events<R: RunnerRoute>(route: &R) -> Check<Vec<LiveEvent>> {
    Ok(stream(route, SubscribeFrom::Start)
        .await?
        .into_iter()
        .filter_map(|frame| frame.event)
        .collect())
}

fn plans<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    model: &PlanModel,
) -> Option<Map<String, Value>> {
    let mut plan = case
        .params(session, "answer the question", "sample", None)
        .get("plan")?
        .as_object()?
        .clone();
    plan.insert("model".into(), json!(model));
    Some(plan)
}

async fn finish<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    sent: &SendReply,
    before: Option<&str>,
) -> Check {
    wait_run_end(case.subject, &session.route, case.declared, before, sent).await?;
    Ok(())
}

async fn change_visible<R: RunnerRoute>(
    route: &R,
    run: &str,
    old: &PlanModel,
    new: &PlanModel,
    from: ModelFrom,
) -> Check {
    let head = head(route).await?;
    if !head.model.as_ref().is_some_and(|m| {
        m.provider == new.provider && m.model == new.model && m.variant == new.variant
    }) {
        return Err(format!(
            "the head does not name the accepted choice {new:?}"
        ));
    }
    let change = head
        .model_change
        .ok_or("the head omitted the waiting model change")?;
    if &change.running != old
        || change.from != from
        || change.failed.is_some()
        || status(route, run).await?.model_change != Some(change)
    {
        return Err("the head and run.status did not agree on the waiting model change".into());
    }
    Ok(())
}

async fn no_change<R: RunnerRoute>(route: &R, run: &str) -> Check {
    if head(route).await?.model_change.is_some() || status(route, run).await?.model_change.is_some()
    {
        return Err("the model change stayed on the head or status after it was gone".into());
    }
    Ok(())
}

fn changed_before_tool(
    events: &[LiveEvent],
    run: &str,
    selected: &PlanModel,
    call_id: &str,
) -> Check {
    let changed = events
        .iter()
        .enumerate()
        .filter_map(|(i, event)| match event {
            LiveEvent::ModelChanged(event) if event.run_id == run && &event.model == selected => {
                Some(i)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let (tool, mid) = events
        .iter()
        .enumerate()
        .find_map(|(i, event)| match event {
            LiveEvent::ToolStarted(event) if event.tool_call_id == call_id => {
                Some((i, event.mid.as_str()))
            }
            _ => None,
        })
        .ok_or("the new model's tool-only response was not replayed")?;
    let first = events
        .iter()
        .position(|event| matches!(event, LiveEvent::MessageStarted(message) if message.mid == mid))
        .unwrap_or(tool);
    if !matches!(changed.as_slice(), [at] if *at < first) {
        return Err(
            "model_changed did not appear once, before the new model's tool-only response".into(),
        );
    }
    Ok(())
}

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    if !case
        .checked_describe()
        .await?
        .declares(groups::MID_RUN_MODEL)
    {
        return Ok(skipped("runner does not declare mid_run_model"));
    }
    if matches!(
        name,
        REFUSED | WAIT_RESUMES | WAIT_STAYS | UNKNOWN | OVERTAKEN
    ) {
        return boundary::run(case, name).await;
    }
    ordinary(case, name).await
}

async fn ordinary<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    use ModelFrom::{NextRun, NextStep};
    let prior = matches!(name, OLD_BASIS | FIXED);
    let same_run = matches!(
        name,
        NEXT_STEP | MIND_CHANGED | REFRESH_PRESERVES | ROWS | FREE
    );
    let first_tool = case.mint.call("first-model-call");
    let second_tool = case.mint.call("new-model-call");
    let (first, first_marker) = case.mint.text("original-model");
    let (second, second_marker) = case.mint.text("next-model");
    let text = || ScriptedTurn::new(vec![ScriptedPart::Text("answer".into())]);
    let mut turns = Vec::new();
    if prior {
        turns.push(text());
    }
    turns.push(ScriptedTurn::new(vec![
        first,
        ScriptedPart::ToolCall(first_tool),
    ]));
    if name == NEXT_STEP {
        turns.push(ScriptedTurn::new(vec![ScriptedPart::ToolCall(
            second_tool.clone(),
        )]));
    }
    turns.extend([ScriptedTurn::new(vec![second]), text()]);
    let mut session = case.open(name, Script { turns }).await?;
    let Some(fixture) = case
        .subject
        .mid_run_model_fixture(&session.name)
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(skipped(
            "adapter supplies no mid-run model selection fixture",
        ));
    };
    let mut starting_plan =
        plans(case, &session, &fixture.initial).ok_or("adapter supplies no admission plan")?;
    let explicit = if name == FIXED {
        let Some(params) = &fixture.explicit_selection else {
            return Ok(skipped("adapter supplies no explicit send model fixture"));
        };
        json!(params)
    } else {
        json!({})
    };
    let note = if name == PLAN_WAITS {
        let Some(note) = case.subject.plan_notes_fixture() else {
            return Ok(skipped(
                "adapter supplies no replacement plan with tools, system text and a note",
            ));
        };
        if !case.checked_describe().await?.declares(groups::PLAN_NOTES) {
            return Ok(skipped("runner does not declare plan_notes"));
        }
        Some(note)
    } else {
        None
    };
    if !held(case, &session.name).await? {
        return Ok(skipped(NO_MODEL_HOLD));
    }
    let mut old_basis = None;
    if prior {
        let sent = send(case, &mut session, json!({"plan":starting_plan})).await?;
        wait_model(case, &session.name).await?;
        old_basis = costs(&session.route, &fixture.selected).await?.basis;
        if old_basis.is_none() {
            release(case, &session.name).await?;
            return Ok(skipped("session does not declare mid_run_model"));
        }
        release(case, &session.name).await?;
        finish(case, &session, &sent, None).await?;
        if !held(case, &session.name).await? {
            return Err("adapter could not hold a second model response".into());
        }
    }
    let mut extra = explicit;
    if !prior {
        extra["plan"] = json!(starting_plan);
    }
    let sent = send(case, &mut session, extra).await?;
    wait_model(case, &session.name).await?;
    let run = run_id(case, &session, &sent).await?;
    let baseline = baseline(&session.route).await?;
    if !session_follows(&baseline) {
        release(case, &session.name).await?;
        return Ok(skipped("session does not declare mid_run_model"));
    }
    let quote = costs(&session.route, &fixture.selected).await?;
    if quote.current != fixture.initial
        || (name == FIXED && quote.basis.is_some())
        || (name != FIXED && quote.run_id.as_deref() != Some(&run))
    {
        return Err(format!(
            "costs exposed the wrong current run or selection: {quote:?}"
        ));
    }
    if name == FREE && (quote.ask || !quote.next_step.is_empty()) {
        return Err(format!("a cost-free change asked a question: {quote:?}"));
    }
    if name == OLD_BASIS && quote.basis == old_basis {
        return Err("the costs basis did not change across runs".into());
    }
    let when = match name {
        NEXT_RUN | MIND_CHANGED => Some(NextRun),
        PLAN_WAITS => None,
        _ => Some(NextStep),
    };
    let basis = match name {
        OLD_BASIS | FIXED => old_basis.as_deref(),
        NO_BASIS => None,
        _ if when == Some(NextStep) => quote.basis.as_deref(),
        _ => None,
    };
    let mut generation = baseline.accepted_generation + 1;
    let plan = note.as_ref().map_or(&starting_plan, |note| &note.plan);
    let mut request = choice(plan, &fixture.selected, generation, when, basis);
    if let Some(note) = &note {
        request["policy"] = json!(NOTES_UNTIL_REBUILD);
        request["system_note"] = json!(note.system_note);
    }
    let mut moment = if when == Some(NextStep) && !matches!(name, OLD_BASIS | NO_BASIS | FIXED) {
        NextStep
    } else {
        NextRun
    };
    let first_reply = refresh(&session.route, &request, when.map(|_| moment)).await?;
    if name == FIXED {
        no_change(&session.route, &run).await?;
    } else {
        change_visible(
            &session.route,
            &run,
            &fixture.initial,
            &fixture.selected,
            moment,
        )
        .await?;
    }
    match name {
        MIND_CHANGED => {
            moment = NextStep;
            generation += 1;
            refresh(
                &session.route,
                &choice(
                    plan,
                    &fixture.selected,
                    generation,
                    Some(moment),
                    quote.basis.as_deref(),
                ),
                Some(moment),
            )
            .await?;
        }
        REFRESH_PRESERVES => {
            generation += 1;
            // The session owner can refresh a different plan member without
            // resetting the moment of an unchanged selection. `interactive` is one
            // that every plan may have, and `true` means the same as leaving it out.
            let mut other_plan = plan.clone();
            if other_plan.remove("interactive") != Some(json!(true)) {
                other_plan.insert("interactive".into(), json!(true));
            }
            refresh(
                &session.route,
                &choice(&other_plan, &fixture.selected, generation, None, None),
                None,
            )
            .await?;
            change_visible(
                &session.route,
                &run,
                &fixture.initial,
                &fixture.selected,
                NextStep,
            )
            .await?;
        }
        TAKE_BACK => {
            generation += 1;
            starting_plan.insert("model".into(), json!(fixture.initial));
            let undo = choice(&starting_plan, &fixture.initial, generation, None, None);
            refresh(&session.route, &undo, None).await?;
            no_change(&session.route, &run).await?;
        }
        _ => (),
    }
    if name == NEXT_STEP {
        // The extra request distinguishes a frozen first request from a
        // provider swap that cancels and reissues it.
        request_models(&requests(case, &session.name).await?, &[&fixture.initial])?;
    }
    release(case, &session.name).await?;
    finish(case, &session, &sent.with_run_id(&run), None).await?;
    no_change(&session.route, &run).await?;
    if name == NEXT_STEP {
        changed_before_tool(
            &model_events(&session.route).await?,
            &run,
            &fixture.selected,
            &second_tool.tool_call_id,
        )?;
        let repeated: RefreshReply = wire(&session.route, ops::SESSION_REFRESH, request).await?;
        if repeated != first_reply {
            return Err("a repeated generation did not return the original choice reply".into());
        }
    }
    if name == TAKE_BACK
        && case.declared.contains(&crate::Capability::LiveEvents)
        && model_events(&session.route).await?.iter().any(|e| {
            matches!(
                e,
                LiveEvent::ModelChanged(_) | LiveEvent::ModelChangeFailed(_)
            )
        })
    {
        return Err("taking back the waiting choice emitted a model change event".into());
    }
    if name == ROWS {
        let rows = display_walk(&session.route, None).await?;
        let assistants: Vec<_> = rows
            .iter()
            .filter(|entry| entry.row.role == "assistant")
            .map(|entry| (entry.row.text.as_str(), entry.row.model.as_deref()))
            .collect();
        let expected = [
            (&first_marker, &fixture.initial),
            (&second_marker, &fixture.selected),
        ];
        if assistants.len() != expected.len()
            || !assistants
                .iter()
                .zip(expected)
                .all(|((text, row), (marker, model))| text == marker && row_names(*row, model))
        {
            return Err(format!(
                "assistant rows did not keep their own model labels: {assistants:?}"
            ));
        }
    }
    let next = send(case, &mut session, json!({})).await?;
    finish(case, &session, &next, Some(&run)).await?;
    let observed = requests(case, &session.name).await?;
    let mut expected = vec![&fixture.initial];
    if prior {
        expected.push(&fixture.initial);
    }
    let next_step = if same_run {
        &fixture.selected
    } else {
        &fixture.initial
    };
    expected.push(next_step);
    if name == NEXT_STEP {
        expected.push(next_step);
    }
    expected.push(if name == TAKE_BACK {
        &fixture.initial
    } else {
        &fixture.selected
    });
    request_models(&observed, &expected)?;
    if let Some(note) = &note {
        let first = &observed[0];
        let waiting = &observed[1];
        let texts = waiting
            .system_text
            .as_ref()
            .ok_or("adapter did not record the waiting request's system text")?;
        if !first.tools.contains(&note.removed_tool)
            || waiting.tools != first.tools
            || texts.iter().chain(&waiting.rendered).any(|text| {
                text.contains(&note.system_note) || text.contains(&note.new_system_text)
            })
        {
            return Err("the old model saw the waiting plan's tools, system text or note".into());
        }
    }
    Ok(Ending::Passed)
}
