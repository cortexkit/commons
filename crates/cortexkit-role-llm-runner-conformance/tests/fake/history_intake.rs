//! A held import whose stored prefix is independent of a queued user turn.

use super::*;
use cortexkit_role_llm_runner::subscribe::{kinds, SubscribeEvent, HISTORY_INTAKE_ENDED};

pub(super) const COMPLETION: &str = "intake_completion";

pub struct Intake {
    texts: Vec<String>,
    stored: usize,
    queued: Option<(RouteStamp, Value)>,
}

pub fn state(world: &World, session: &str, finished: bool) -> Option<String> {
    if finished {
        return (world.defects.history_intake == Some("event_stale_head"))
            .then(|| "running".into());
    }
    let intakes = world.intakes.lock().unwrap();
    let intake = intakes.get(session)?;
    if world.defects.history_intake == Some("early_marker") && intake.stored > 1 {
        None
    } else {
        Some("running".into())
    }
}

pub fn intercept_send(
    module: &Module,
    stamp: &RouteStamp,
    session: &str,
    params: &Value,
) -> Option<Reply> {
    let mut intakes = module.world.intakes.lock().unwrap();
    let intake = intakes.get_mut(session)?;
    match module.world.defects.history_intake {
        Some("send_refused") => Some(invalid("history_intake")),
        Some("run_early") => None,
        _ => {
            intake.queued = Some((stamp.clone(), params.clone()));
            Some(Reply::Response(
                json!({"state":"pending","submission_id":params["send_id"]}),
            ))
        }
    }
}

fn module(subject: &FakeSubject) -> Arc<Module> {
    // A dedicated restart experiment may be newer than the shared live runner.
    subject
        .modules
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|module| module.alive.load(Ordering::SeqCst))
        .unwrap()
        .clone()
}

pub fn begin(subject: &FakeSubject, session: &str, texts: &[String]) -> Result<bool, HarnessError> {
    if !subject.defects.history_intake_fixture {
        return Ok(false);
    }
    let module = module(subject);
    module
        .commit(
            session,
            json!({"kind":"start", "owner":subject.owner_stamp().principal,
        "lineage":format!("intake-{session}"), "tools":[SCRIPTED_TOOL]}),
        )
        .map_err(|_| HarnessError::new("killed beginning intake"))?;
    module.world.intakes.lock().unwrap().insert(
        session.into(),
        Intake {
            texts: texts.to_vec(),
            stored: 0,
            queued: None,
        },
    );
    append(&module, session, &texts[0], false, false)?;
    module
        .world
        .intakes
        .lock()
        .unwrap()
        .get_mut(session)
        .unwrap()
        .stored = 1;
    Ok(true)
}

fn append(
    module: &Module,
    session: &str,
    text: &str,
    bump_version: bool,
    finish: bool,
) -> Result<(), HarnessError> {
    module.commit(session, json!({"kind":"intake_chunk","body":{"role":"user","text":text},"bump_version":bump_version,"finish":finish}))
        .map_err(|_| HarnessError::new("killed storing intake chunk"))
}

/// Store the final message and completion together, then replay their controls
/// in the same order. The marker clears with that final import record.
pub(super) fn apply(world: &World, sess: &mut Sess, record: &Value) {
    let finish = record["finish"] == true;
    let fault = world.defects.history_intake;
    let emit = finish && !world.defects.history_intake_legacy && fault != Some("event_missing");
    if emit && fault == Some("event_early") {
        sess.events.push(COMPLETION.into());
    }
    let before = sess
        .messages
        .iter()
        .map(|message| message.mid.clone())
        .collect();
    sess.events.push("intake_chunk".into());
    let ordinal = sess.push(record["body"].clone(), "", vec![]);
    sess.at_mut(ordinal).written_at = record["at"].as_u64().unwrap_or(1);
    live_events(sess, "intake_chunk", record, &before, world);
    if record["bump_version"] == true {
        sess.history_version += 1;
    }
    if finish {
        sess.intake_finished = true;
    }
    if emit && fault != Some("event_early") {
        sess.events.push(COMPLETION.into());
        if fault == Some("event_duplicate") {
            sess.events.push(COMPLETION.into());
        }
    }
}

pub(super) fn completion_frame(world: &World, cursor: Map<String, Value>) -> SubscribeEvent {
    let mut event = SubscribeEvent {
        kind: kinds::CONTROL.into(),
        cursor: (world.defects.history_intake != Some("event_no_cursor")).then_some(cursor),
        body: Map::new(),
    };
    event
        .body
        .insert("runner_event".into(), json!(HISTORY_INTAKE_ENDED));
    event
}

pub fn advance(subject: &FakeSubject, session: &str, finish: bool) -> Result<bool, HarnessError> {
    let module = module(subject);
    let (texts, start) = {
        let intakes = module.world.intakes.lock().unwrap();
        let Some(intake) = intakes.get(session) else {
            return Ok(false);
        };
        (intake.texts.clone(), intake.stored)
    };
    let end = if finish { texts.len() } else { start + 1 };
    for (index, text) in texts.iter().enumerate().take(end).skip(start) {
        append(
            &module,
            session,
            text,
            !finish && subject.defects.history_intake == Some("version"),
            finish && index + 1 == end,
        )?;
    }
    if finish {
        let intake = module
            .world
            .intakes
            .lock()
            .unwrap()
            .remove(session)
            .unwrap();
        if let Some((stamp, params)) = intake.queued {
            module
                .send(&stamp, session, params)
                .map_err(|_| HarnessError::new("killed releasing intake send"))?;
        }
    } else {
        module
            .world
            .intakes
            .lock()
            .unwrap()
            .get_mut(session)
            .unwrap()
            .stored = end;
    }
    Ok(true)
}
