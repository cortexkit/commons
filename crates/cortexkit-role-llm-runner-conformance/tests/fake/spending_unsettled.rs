use super::*;
use cortexkit_role_llm_runner_conformance::{
    SpendCheckActivity, SpendingUnsettledAnswer as Answer, SpendingUnsettledPoint as Point,
};

const CODE: &str = "spending_unsettled";

pub(super) struct Fixture {
    point: Point,
    answer: Answer,
    activity: SpendCheckActivity,
    choices: Vec<Option<String>>,
    last_check_ms: u64,
    routed: bool,
}

pub(super) fn configure(world: &World, session: &str, point: Point, answer: Answer) {
    let mut fixtures = world.unsettled_checks.lock().unwrap();
    let entry = fixtures.entry(session.into()).or_insert_with(|| Fixture {
        point,
        routed: matches!(answer, Answer::RoutingWait { .. }),
        answer: answer.clone(),
        activity: SpendCheckActivity::default(),
        choices: Vec::new(),
        last_check_ms: 0,
    });
    entry.answer = answer;
}

fn fault(world: &World, session: &str) -> Option<&'static str> {
    world.defects.spending_unsettled.and_then(|(case, fault)| {
        let matches_cache =
            case == "spending_unsettled_skips_cache_warmup" && session.starts_with("cf-keep-warm-");
        (matches_cache || session.starts_with(&format!("cf-{case}-"))).then_some(fault)
    })
}

fn now(world: &World) -> u64 {
    1_790_000_000_000 + world.retention_clock_advanced_ms.load(Ordering::SeqCst)
}

pub(super) fn activity(world: &World, session: &str) -> Option<SpendCheckActivity> {
    world
        .unsettled_checks
        .lock()
        .unwrap()
        .get(session)
        .map(|fixture| fixture.activity.clone())
}

pub(super) fn choices(world: &World, session: &str) -> Vec<Option<String>> {
    world
        .unsettled_checks
        .lock()
        .unwrap()
        .get(session)
        .map(|fixture| fixture.choices.clone())
        .unwrap_or_default()
}

fn point(world: &World, session: &str) -> Option<Point> {
    world
        .unsettled_checks
        .lock()
        .unwrap()
        .get(session)
        .map(|fixture| fixture.point)
}

pub(super) fn hold_before_chat(world: &World, session: &str) -> bool {
    point(world, session) == Some(Point::BeforeReceipt)
}

pub(super) fn keeps_receipt(world: &World, session: &str) -> bool {
    point(world, session) == Some(Point::AfterReceipt)
}

pub(super) fn omit_warm(world: &World, session: &str) -> bool {
    let mut fixtures = world.unsettled_checks.lock().unwrap();
    let Some(fixture) = fixtures
        .get_mut(session)
        .filter(|fixture| fixture.point == Point::CacheWarmup)
    else {
        return false;
    };
    fixture.activity.spending_checks += 1;
    fixture.answer == Answer::Wait && fault(world, session) != Some("warms_anyway")
}

pub(super) fn model_called(world: &World, session: &str, step: usize) {
    if let Some(fixture) = world.unsettled_checks.lock().unwrap().get_mut(session) {
        let account = if fault(world, session) == Some("moves_account") && step > 0 {
            "other-account"
        } else {
            "held-account"
        };
        fixture
            .activity
            .model_targets
            .push((account.into(), "script".into()));
    }
}

fn paused(
    module: &Module,
    session: &str,
    id: &str,
    since_ms: u64,
    deadline_ms: u64,
    reason: &str,
    choice: Option<&str>,
) -> Result<(), Killed> {
    module.commit(session, json!({"kind":"routing_pause","run_id":id,"state":"paused","reason":reason,
        "awaits":{"party":"runner","reason":reason,"since_ms":since_ms,"deadline_ms":deadline_ms},"spending_choice":choice}))
}

pub(super) fn before_step(
    module: &Module,
    session: &str,
    id: &str,
    step: usize,
) -> Result<bool, Killed> {
    let at = now(&module.world);
    let mut fixtures = module.world.unsettled_checks.lock().unwrap();
    let Some(fixture) = fixtures.get_mut(session) else {
        return Ok(false);
    };
    let applies = match fixture.point {
        Point::BeforeReceipt | Point::AfterReceipt => step == 0,
        Point::BetweenSteps => step > 0,
        _ => false,
    };
    if !applies || fixture.answer == Answer::Allow {
        return Ok(false);
    }
    fixture.activity.spending_checks += 1;
    fixture.last_check_ms = at;
    if fixture.routed {
        fixture.choices.push(None);
    }
    let choice = match &fixture.answer {
        Answer::RoutingWait { choice: None } => {
            if fault(&module.world, session) == Some("repeats_missing_choice") {
                fixture.choices.push(None);
            }
            drop(fixtures);
            finish(module, session, id, at)?;
            return Ok(true);
        }
        Answer::RoutingWait { choice } => choice.clone(),
        _ => None,
    };
    drop(fixtures);
    paused(
        module,
        session,
        id,
        at,
        at + 30_000,
        CODE,
        choice.as_deref(),
    )?;
    Ok(true)
}

fn finish(module: &Module, session: &str, id: &str, at: u64) -> Result<(), Killed> {
    let defect = fault(&module.world, session);
    let code = if defect == Some("wrong_terminal_code") {
        errors::SPEND_CHECK_UNAVAILABLE
    } else {
        errors::SPENDING_UNSETTLED
    };
    let mut record = json!({"kind":"terminal", "run_id":id,"state":"error",
        "error":{"class":"transient","message":"Earlier spending is still being added up.","provider_code":code},
        "awaits":{"party":"caller","since_ms":at}});
    if let Some((send_id, _)) =
        module.sessions.lock().unwrap()[session]
            .sends
            .iter()
            .find(|(_, send)| {
                send.run_id == id && (send.row_id.is_empty() || defect == Some("erases_receipt"))
            })
    {
        record["send_id"] = json!(send_id);
        record["not_delivered_reason"] = json!(code);
    }
    module.commit(session, record)
}

pub(super) fn tick(module: &Module, session: &str) -> Result<(), Killed> {
    let Some(run) = module
        .sessions
        .lock()
        .unwrap()
        .get(session)
        .and_then(|sess| sess.runs.last())
        .filter(|run| run.reason.as_deref() == Some(CODE))
        .cloned()
    else {
        return Ok(());
    };
    let awaits = run.awaits.as_ref().unwrap();
    let deadline = awaits.deadline_ms.unwrap();
    let at = now(&module.world);
    if at >= deadline {
        return finish(module, session, &run.run_id, at);
    }
    let mut fixtures = module.world.unsettled_checks.lock().unwrap();
    let fixture = fixtures.get_mut(session).unwrap();
    if at < fixture.last_check_ms + 1_000 {
        return Ok(());
    }
    fixture.last_check_ms = at;
    fixture.activity.spending_checks += 1;
    let defect = fault(&module.world, session);
    if fixture.routed {
        let echoed = if defect == Some("loses_choice_on_restart")
            && module.replayed.load(Ordering::SeqCst)
        {
            None
        } else {
            run.spending_choice.clone()
        };
        fixture.choices.push(echoed);
    }
    let answer = fixture.answer.clone();
    if answer == Answer::RoutingRejectsChoice && defect == Some("strips_rejected_choice") {
        fixture.choices.push(None);
    }
    drop(fixtures);
    match answer {
        Answer::RoutingRejectsChoice => finish(module, session, &run.run_id, at),
        Answer::Allow => {
            module.commit(
                session,
                json!({"kind":"routing_resume","state":"active","run_id":run.run_id}),
            )?;
            module.drive(session, &run.run_id)
        }
        Answer::Silent if defect == Some("silence_extends_deadline") => paused(
            module,
            session,
            &run.run_id,
            awaits.since_ms,
            deadline + 60_000,
            CODE,
            None,
        ),
        Answer::Silent if defect == Some("silence_changes_reason") => paused(
            module,
            session,
            &run.run_id,
            awaits.since_ms,
            deadline,
            "spend_check",
            None,
        ),
        _ => Ok(()),
    }
}
