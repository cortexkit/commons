use super::*;
use cortexkit_role_llm_runner_conformance::{SpendCheckActivity, SpendLimitPoint};

#[derive(Default)]
pub(super) struct Fixture {
    point: Option<SpendLimitPoint>,
    activity: SpendCheckActivity,
}

fn fault(world: &World, session: &str) -> Option<&'static str> {
    world
        .defects
        .spend_check_wait
        .and_then(|(case, fault)| session.starts_with(&format!("cf-{case}-")).then_some(fault))
}

fn now(world: &World) -> u64 {
    1_790_000_000_000 + world.retention_clock_advanced_ms.load(Ordering::SeqCst)
}

pub(super) fn activity(world: &World, session: &str) -> SpendCheckActivity {
    world
        .spend_checks
        .lock()
        .unwrap()
        .get(session)
        .map(|fixture| fixture.activity.clone())
        .unwrap_or_default()
}

pub(super) fn hold_before_chat(world: &World, session: &str) -> bool {
    world
        .spend_checks
        .lock()
        .unwrap()
        .get(session)
        .and_then(|fixture| fixture.point)
        == Some(SpendLimitPoint::BeforeFirstStep)
}

/// The first answer doesn't say yet what the send waits for.
pub(super) fn shown_later(world: &World, session: &str) -> bool {
    matches!(fault(world, session), Some("shown_later" | "never_shown"))
}

pub(super) fn never_shown(world: &World, session: &str) -> bool {
    fault(world, session) == Some("never_shown")
}

pub(super) fn model_called(world: &World, session: &str, step: usize) {
    if let Some(fixture) = world.spend_checks.lock().unwrap().get_mut(session) {
        let account = if fault(world, session) == Some("moves_account") && step > 0 {
            "other-account"
        } else {
            "original-account"
        };
        fixture
            .activity
            .model_targets
            .push((account.to_owned(), "script".to_owned()));
    }
}

pub(super) fn configure(
    subject: &FakeSubject,
    session: &str,
    point: Option<SpendLimitPoint>,
) -> Result<(), Killed> {
    let world = subject.world();
    world
        .spend_checks
        .lock()
        .unwrap()
        .entry(session.to_owned())
        .or_default()
        .point = point;
    for module in subject.modules.lock().unwrap().clone() {
        if !module.alive.load(Ordering::SeqCst) {
            continue;
        }
        let current = module
            .sessions
            .lock()
            .unwrap()
            .get(session)
            .and_then(|s| s.runs.last().cloned());
        let Some(run) = current else { continue };
        match (point, run.reason.as_deref()) {
            (None, Some("spend_check")) => {
                module.commit(
                    session,
                    json!({"kind":"routing_resume", "run_id":run.run_id, "state":"active"}),
                )?;
                module.drive(session, &run.run_id)?;
            }
            (Some(_), Some("spend_limit")) => {
                // The dependency wakes the runner, but its outcome check gets no answer.
                world
                    .spend_checks
                    .lock()
                    .unwrap()
                    .get_mut(session)
                    .unwrap()
                    .activity
                    .spending_checks += 1;
                if fault(&world, session) == Some("loses_card") {
                    module.commit(session, json!({"kind":"routing_pause","run_id":run.run_id,"state":"paused","reason":"spend_check"}))?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn before_step(
    module: &Module,
    session: &str,
    run_id: &str,
    step: usize,
) -> Result<bool, Killed> {
    let fault = fault(&module.world, session);
    {
        let mut fixtures = module.world.spend_checks.lock().unwrap();
        let Some(fixture) = fixtures.get_mut(session) else {
            return Ok(false);
        };
        let unavailable = match fixture.point {
            Some(SpendLimitPoint::BeforeFirstStep) => true,
            Some(SpendLimitPoint::AfterToolResults) => step > 0,
            None => false,
        };
        if !unavailable {
            return Ok(false);
        }
        fixture.activity.spending_checks += 1;
        if fault == Some("asks_for_card") {
            fixture.activity.cards_requested += 1;
        }
    }
    let run = module.sessions.lock().unwrap()[session]
        .run(run_id)
        .unwrap()
        .clone();
    let since = now(&module.world);
    let mut awaits = json!({"party":"runner","reason":"spend_check","since_ms":since});
    if step == 0 || run.on_spend_limit == OnSpendLimit::Refuse {
        awaits["deadline_ms"] = json!(since + 60_000);
    }
    module.commit(session, json!({"kind":"routing_pause","run_id":run_id,"state":"paused","reason":"spend_check","awaits":awaits}))?;
    Ok(true)
}

pub(super) fn tick(module: &Module, session: &str) -> Result<(), Killed> {
    let Some(sess) = module.sessions.lock().unwrap().get(session).cloned() else {
        return Ok(());
    };
    let Some(run) = sess
        .runs
        .last()
        .filter(|run| run.reason.as_deref() == Some("spend_check"))
    else {
        return Ok(());
    };
    let Some(deadline) = run.awaits.as_ref().and_then(|awaits| awaits.deadline_ms) else {
        return Ok(());
    };
    let at = now(&module.world);
    let fault = fault(&module.world, session);
    if at < deadline || fault == Some("ignores_deadline") {
        return Ok(());
    }
    let code = if fault == Some("wrong_ending") {
        errors::SPEND_LIMIT_REACHED
    } else {
        errors::SPEND_CHECK_UNAVAILABLE
    };
    let mut record = json!({"kind":"terminal", "run_id":run.run_id, "state":"error",
        "error":{"class":"transient","message":"Spending limits cannot be checked right now.","provider_code":code},
        "awaits":{"party":"caller","since_ms":at}});
    if let Some((send_id, _)) = sess
        .sends
        .iter()
        .find(|(_, send)| send.run_id == run.run_id && send.row_id.is_empty())
    {
        record["send_id"] = json!(send_id);
        record["not_delivered_reason"] = json!(code);
    }
    module.commit(session, record)
}
