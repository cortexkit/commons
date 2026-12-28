use std::{collections::BTreeSet, future::Future, path::Path};

use cortexkit_role_harness::CrashDriver;
use cortexkit_role_llm_runner::{
    head_selection::ModelFrom,
    run::{RunReason, RunState},
};

use super::*;
use crate::{
    drive::{Mint, MAX_POLLS},
    Capability,
};

use MidRunModelIngress as Ingress;
use MidRunModelStage as Stage;

async fn stage<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &str,
    model: &PlanModel,
    action: Stage,
) -> Check<bool> {
    case.subject
        .stage_mid_run_model(session, model, action)
        .await
        .map_err(|e| e.to_string())
}

async fn journal<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    session: &str,
) -> Check<Option<Vec<Ingress>>> {
    case.subject
        .mid_run_model_ingress(session)
        .await
        .map_err(|e| e.to_string())
}

async fn observed<S: LlmRunnerSubject>(case: &Case<'_, S>, session: &str) -> Check<Vec<Ingress>> {
    journal(case, session)
        .await?
        .ok_or_else(|| "the adapter stopped reporting router and model ingress".into())
}

fn admissions<'a>(
    journal: &'a [Ingress],
    run: &str,
    want: &PlanModel,
) -> Vec<(usize, &'a str, Option<&'a str>)> {
    journal
        .iter()
        .enumerate()
        .filter_map(|(i, event)| match event {
            Ingress::Admission {
                run_id,
                admission_id,
                model,
                card,
            } if run_id == run && model == want => {
                Some((i, admission_id.as_str(), card.as_deref()))
            }
            _ => None,
        })
        .collect()
}

fn received<'a>(journal: &'a [Ingress], run: &str) -> Vec<(usize, &'a str, &'a PlanModel)> {
    journal
        .iter()
        .enumerate()
        .filter_map(|(i, event)| match event {
            Ingress::ModelRequest {
                run_id,
                admission_id,
                model,
            } if run_id == run => Some((i, admission_id.as_str(), model)),
            _ => None,
        })
        .collect()
}

fn new_admission<'a>(
    journal: &'a [Ingress],
    run: &str,
    new: &PlanModel,
) -> Check<(usize, &'a str)> {
    match admissions(journal, run, new).as_slice() {
        [(index, id, Some("never"))] => Ok((*index, *id)),
        seen => Err(format!(
            "expected one new account question with card: never: {seen:?}"
        )),
    }
}

async fn failed<R: RunnerRoute>(route: &R, run: &str, fixture: &MidRunModelFixture) -> Check {
    let head = head(route).await?;
    if head.model.as_ref().map(|m| m.model.as_str()) != Some(fixture.selected.model.as_str()) {
        return Err("a refusal discarded the session's choice".into());
    }
    let change = head
        .model_change
        .ok_or("model_change is missing on the head after refusal")?;
    let failure = change
        .failed
        .as_ref()
        .ok_or("the head omitted the change failure")?;
    if change.from != ModelFrom::NextRun
        || change.running != fixture.initial
        || failure.at_ms < change.since_ms
    {
        return Err("the failed change did not fall back to the running model and next_run".into());
    }
    let events = model_events(route).await?;
    let matching: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            LiveEvent::ModelChangeFailed(failed) if failed.run_id == run => Some(failed),
            _ => None,
        })
        .collect();
    if !matches!(matching.as_slice(), [event] if event.model == fixture.selected && event.causes == failure.causes)
    {
        return Err(
            "model_change_failed did not carry the same choice and causes as the head".into(),
        );
    }
    if status(route, run).await?.model_change != Some(change) {
        return Err("run.status and session.head disagree after model change failure".into());
    }
    Ok(())
}

fn check_readmission(entries: &[Ingress], run: &str, fixture: &MidRunModelFixture) -> Check {
    let [(_, before, old), (attempt_at, attempted, new), (resume_at, resumed, fallback), ..] =
        received(entries, run)[..]
    else {
        return Err("expected old, new and resumed old model requests".into());
    };
    let (asked, change_id) = new_admission(entries, run, &fixture.selected)?;
    if old != &fixture.initial
        || new != &fixture.selected
        || fallback != old
        || attempted != change_id
        || before == attempted
        || resumed == before
        || resumed == attempted
        || asked >= attempt_at
    {
        return Err(
            "the refused request did not resume the old model under a fresh admission".into(),
        );
    }
    let ended = entries.iter().position(|event| matches!(event, Ingress::RunFinished {run_id, admission_id} if run_id == run && admission_id == attempted));
    let reacquired = admissions(entries, run, &fixture.initial)
        .into_iter()
        .find(|(_, id, _)| *id == resumed);
    if !matches!((ended, reacquired), (Some(end), Some((ask, _, _))) if attempt_at < end && end < ask && ask < resume_at)
        || entries.iter().any(|entry| matches!(entry, Ingress::AccountRelease {run_id, admission_id} if run_id == run && admission_id == attempted))
    {
        return Err("the started admission was not ended by run_finished before asking for the old model again".into());
    }
    Ok(())
}

async fn wait_for<S, T, F>(
    case: &Case<'_, S>,
    why: &str,
    mut check: impl FnMut() -> F + Send,
) -> Check<T>
where
    S: LlmRunnerSubject,
    F: Future<Output = Check<Option<T>>> + Send,
{
    for _ in 0..MAX_POLLS {
        if let Some(result) = check().await? {
            return Ok(result);
        }
        case.subject.pause().await;
    }
    Err(format!("timed out waiting for {why}"))
}

pub(super) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    name: &str,
) -> Check<Ending> {
    let waiting = matches!(name, WAIT_RESUMES | WAIT_STAYS);
    let first_tool = case.mint.call("first-account-step");
    let mut second_tool = case.mint.call("hold-after-refusing-change");
    second_tool.hold = true;
    let answer = || ScriptedTurn::new(vec![ScriptedPart::Text("answer".into())]);
    let turns = if waiting {
        vec![answer()]
    } else {
        let mut turns = vec![ScriptedTurn::new(vec![ScriptedPart::ToolCall(first_tool)])];
        if name == REFUSED {
            turns.push(ScriptedTurn::new(vec![ScriptedPart::ToolCall(
                second_tool.clone(),
            )]));
        }
        turns.extend([answer(), answer()]);
        turns
    };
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
    if journal(case, &session.name).await?.is_none() {
        return Ok(skipped(
            "adapter supplies no independent router and model ingress journal",
        ));
    }
    let action = match name {
        WAIT_STAYS => Some(Stage::RefuseAdmission),
        REFUSED => Some(Stage::RefuseUnchargedRequest),
        UNKNOWN => Some(Stage::LoseRequestOutcome),
        OVERTAKEN => Some(Stage::HoldAdmission),
        _ => None,
    };
    if let Some(action) = action {
        if !stage(case, &session.name, &fixture.selected, action).await? {
            return Ok(skipped(&format!("adapter cannot stage {action:?}")));
        }
    }
    if waiting {
        if !stage(case, &session.name, &fixture.initial, Stage::WaitForAccount).await? {
            return Ok(skipped(
                "adapter cannot stage a running run waiting for an account",
            ));
        }
    } else if !held(case, &session.name).await? {
        return Ok(skipped(NO_MODEL_HOLD));
    }
    let plan =
        plans(case, &session, &fixture.initial).ok_or("adapter supplies no admission plan")?;
    let sent = send(case, &mut session, json!({"plan":plan})).await?;
    if !waiting {
        wait_model(case, &session.name).await?;
    }
    let run = run_id(case, &session, &sent).await?;
    if waiting {
        wait_for(case, "the original account wait", || async {
            let state = status(&session.route, &run).await?;
            Ok(awaits_account(&state).then_some(()))
        })
        .await?;
    }
    let baseline = baseline(&session.route).await?;
    if !session_follows(&baseline) {
        if !waiting {
            release(case, &session.name).await?;
        }
        return Ok(skipped("session does not declare mid_run_model"));
    }
    let basis = costs(&session.route, &fixture.selected)
        .await?
        .basis
        .ok_or("costs omitted basis for the following run")?;
    let generation = baseline.accepted_generation + 1;
    let request = choice(
        &plan,
        &fixture.selected,
        generation,
        Some(ModelFrom::NextStep),
        Some(&basis),
    );
    refresh(&session.route, &request, Some(ModelFrom::NextStep)).await?;
    if !waiting {
        release(case, &session.name).await?;
    }
    match name {
        REFUSED => {
            case.subject
                .await_tool_call(&second_tool.arguments)
                .await
                .map_err(|e| e.to_string())?;
            let result = failed(&session.route, &run, &fixture).await;
            case.subject
                .release_tool_call(&second_tool.arguments)
                .await
                .map_err(|e| e.to_string())?;
            result?;
            finish(case, &session, &sent.clone().with_run_id(&run), None).await?;
            let entries = observed(case, &session.name).await?;
            check_readmission(&entries, &run, &fixture)?;
            let sequence = received(&entries, &run)
                .into_iter()
                .map(|(_, _, model)| model)
                .collect::<Vec<_>>();
            if sequence
                != [
                    &fixture.initial,
                    &fixture.selected,
                    &fixture.initial,
                    &fixture.initial,
                ]
            {
                return Err("the refused change was tried again in the same run".into());
            }
            no_change(&session.route, &run).await?;
            let next = send(case, &mut session, json!({})).await?;
            finish(case, &session, &next, Some(&run)).await?;
            let entries = observed(case, &session.name).await?;
            if !matches!(entries.iter().rev().find(|e| matches!(e, Ingress::ModelRequest {..})), Some(Ingress::ModelRequest {run_id, model, ..}) if run_id != &run && model == &fixture.selected)
            {
                return Err("the next run did not use the refused change's selection".into());
            }
        }
        WAIT_STAYS => {
            wait_for(case, "the reported model change failure", || async {
                let ready = head(&session.route)
                    .await?
                    .model_change
                    .is_some_and(|change| change.failed.is_some());
                Ok(ready.then_some(()))
            })
            .await?;
            failed(&session.route, &run, &fixture).await?;
            let state = status(&session.route, &run).await?;
            if !awaits_account(&state)
                || !received(&observed(case, &session.name).await?, &run).is_empty()
            {
                return Err("the original account wait did not survive the refused change".into());
            }
        }
        WAIT_RESUMES => {
            finish(case, &session, &sent.with_run_id(&run), None).await?;
            let entries = observed(case, &session.name).await?;
            let (_, admitted) = new_admission(&entries, &run, &fixture.selected)?;
            if !matches!(received(&entries, &run).as_slice(), [(_, id, model)] if *model == &fixture.selected && *id == admitted)
            {
                return Err(
                    "the waiting run did not immediately send its first request to the new model"
                        .into(),
                );
            }
        }
        UNKNOWN => check_unknown(case, &session, &run, &fixture).await?,
        OVERTAKEN => overtake(case, &session, &run, &fixture, &plan, generation).await?,
        _ => return Err(format!("unknown model boundary case {name}")),
    }
    Ok(Ending::Passed)
}

fn awaits_account(status: &RunStatus) -> bool {
    status.state == "paused"
        || matches!(
            status.awaits.as_ref().and_then(|a| a.reason.as_ref()),
            Some(RunReason::AccountLimit | RunReason::AccountFree)
        )
}

async fn check_unknown<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    run: &str,
    fixture: &MidRunModelFixture,
) -> Check {
    wait_for(
        case,
        "the run to report the unknown request outcome",
        || async {
            let state = status(&session.route, run).await?;
            let entries = observed(case, &session.name).await?;
            let new_request = received(&entries, run)
                .iter()
                .any(|(_, _, model)| *model == &fixture.selected);
            let seen = new_request
                && (RunState::parse(&state.state).is_terminal()
                    || state.state == "paused"
                    || state.awaits.is_some());
            Ok(seen.then_some(()))
        },
    )
    .await?;
    no_change(&session.route, run).await?;
    let events = model_events(&session.route).await?;
    if events.iter().filter(|event| matches!(event, LiveEvent::ModelChanged(changed) if changed.run_id == run && changed.model == fixture.selected)).count() != 1
        || events.iter().any(|event| matches!(event, LiveEvent::ModelChangeFailed(failed) if failed.run_id == run))
    {
        return Err("the unknown outcome did not commit the new selection and emit model_changed".into());
    }
    let entries = observed(case, &session.name).await?;
    let (asked, admitted) = new_admission(&entries, run, &fixture.selected)?;
    let sequence = received(&entries, run);
    if !matches!(sequence.as_slice(), [(_, old_id, old), (first, new_id, new), later @ ..]
        if *old == &fixture.initial && *new == &fixture.selected && *new_id == admitted && old_id != new_id && asked < *first
        && later.iter().all(|(_, _, model)| *model == &fixture.selected)
        && entries.iter().enumerate().any(|(i, item)| matches!(item, Ingress::RunFinished {run_id, admission_id} if run_id == run && admission_id == old_id && *first < i)))
    {
        return Err(
            "unknown outcome retried on the old model or did not end its used admission".into(),
        );
    }
    Ok(())
}

async fn overtake<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    session: &Session<S::Route>,
    run: &str,
    fixture: &MidRunModelFixture,
    plan: &Map<String, Value>,
    generation: u64,
) -> Check {
    let overtaken = wait_for(case, "the first account question", || async {
        let entries = observed(case, &session.name).await?;
        Ok(admissions(&entries, run, &fixture.selected)
            .first()
            .map(|(_, id, _)| (*id).to_owned()))
    })
    .await?;
    let quote = costs(&session.route, &fixture.alternate).await?;
    let request = choice(
        plan,
        &fixture.alternate,
        generation + 1,
        Some(ModelFrom::NextStep),
        quote.basis.as_deref(),
    );
    refresh(&session.route, &request, Some(ModelFrom::NextStep)).await?;
    if !stage(
        case,
        &session.name,
        &fixture.selected,
        Stage::ReleaseAdmission,
    )
    .await?
    {
        return Err("the adapter could not release the overtaken account question".into());
    }
    finish(
        case,
        session,
        &SendReply::new("pending").with_run_id(run),
        None,
    )
    .await?;
    let entries = observed(case, &session.name).await?;
    let (asked, used) = new_admission(&entries, run, &fixture.alternate)?;
    if !matches!(received(&entries, run).as_slice(), [(_, _, old), (at, id, new)] if *old == &fixture.initial && *new == &fixture.alternate && *id == used && asked < *at)
        || !entries.iter().any(|event| matches!(event, Ingress::AccountRelease {run_id, admission_id} if run_id == run && admission_id == &overtaken))
        || model_events(&session.route).await?.iter().any(|event| matches!(event, LiveEvent::ModelChangeFailed(failed) if failed.run_id == run))
    {
        return Err("the overtaken admission was not returned silently, or the latest choice did not take over".into());
    }
    Ok(())
}

pub(crate) async fn restart<S: LlmRunnerSubject<Route: RunnerRoute>>(
    subject: &S,
    work: &Path,
    declared: &BTreeSet<Capability>,
    mint: &Mint,
) -> Check<Ending> {
    let root = work.join(RESTART);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let mut driver = CrashDriver::new(subject);
    let handle = driver.spawn(&root).await.map_err(|e| e.to_string())?;
    let case = Case {
        subject,
        handle: &handle,
        declared,
        mint,
    };
    if !case
        .checked_describe()
        .await?
        .declares(groups::MID_RUN_MODEL)
    {
        return Ok(skipped("runner does not declare mid_run_model"));
    }
    let script = Script {
        turns: vec![
            ScriptedTurn::new(vec![ScriptedPart::ToolCall(
                mint.call("restart-model-change"),
            )]),
            ScriptedTurn::new(vec![ScriptedPart::Text("answer after restart".into())]),
        ],
    };
    let mut session = case.open(RESTART, script).await?;
    let Some(fixture) = subject
        .mid_run_model_fixture(&session.name)
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(skipped(
            "adapter supplies no mid-run model selection fixture",
        ));
    };
    if journal(&case, &session.name).await?.is_none() {
        return Ok(skipped(
            "adapter supplies no independent router and model ingress journal",
        ));
    }
    if !stage(
        &case,
        &session.name,
        &fixture.selected,
        Stage::StopBeforeRequest,
    )
    .await?
    {
        return Ok(skipped(
            "adapter cannot stop after recording a selection and before dispatch",
        ));
    }
    if !held(&case, &session.name).await? {
        return Ok(skipped(NO_MODEL_HOLD));
    }
    let plan =
        plans(&case, &session, &fixture.initial).ok_or("adapter supplies no admission plan")?;
    let sent = send(&case, &mut session, json!({"plan":plan})).await?;
    wait_model(&case, &session.name).await?;
    let run = run_id(&case, &session, &sent).await?;
    let baseline = baseline(&session.route).await?;
    if !session_follows(&baseline) {
        release(&case, &session.name).await?;
        return Ok(skipped("session does not declare mid_run_model"));
    }
    let quote = costs(&session.route, &fixture.selected).await?;
    let request = choice(
        &plan,
        &fixture.selected,
        baseline.accepted_generation + 1,
        Some(ModelFrom::NextStep),
        quote.basis.as_deref(),
    );
    refresh(&session.route, &request, Some(ModelFrom::NextStep)).await?;
    release(&case, &session.name).await?;
    if !stage(&case, &session.name, &fixture.selected, Stage::AwaitStop).await? {
        return Err("the adapter did not observe the staged runner stop".into());
    }
    let before = observed(&case, &session.name).await?;
    let (_, admitted) = new_admission(&before, &run, &fixture.selected)?;
    if !matches!(received(&before, &run).as_slice(), [(_, _, model)] if *model == &fixture.initial)
    {
        return Err(
            "the runner did not stop between the durable choice and its first request".into(),
        );
    }
    let Session { name, route, .. } = session;
    drop(route);
    drop(handle);
    let handle = subject.restart(&root).await.map_err(|e| e.to_string())?;
    let route = subject
        .session_route(&handle, &name, &subject.owner_stamp())
        .await
        .map_err(|e| e.to_string())?;
    wait_run_end(subject, &route, declared, None, &sent.with_run_id(&run)).await?;
    let after = subject
        .mid_run_model_ingress(&name)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("the adapter stopped reporting router and model ingress after restart")?;
    if !matches!(received(&after, &run).as_slice(), [(_, _, old), (_, id, new)] if *old == &fixture.initial && *new == &fixture.selected && *id == admitted)
        || admissions(&after, &run, &fixture.selected)
            .iter()
            .any(|(_, id, card)| *id != admitted || *card != Some("never"))
    {
        return Err(
            "restart forgot the accepted change or started it under a new admission".into(),
        );
    }
    no_change(&route, &run).await?;
    Ok(Ending::Passed)
}
