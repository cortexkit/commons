//! Fake publication seam and an independent reader of its on-disk records.

use super::*;
use cortexkit_role_llm_runner::step_events::{StepFinished, StepRef};
use cortexkit_role_llm_runner_conformance::step_events::{
    PublishedStep, RecordedStep, StepEventObservation,
};

// Neutralizing these deliberate defects must make their self-tests go red.
const STEP_EVENT_DEFECTS_ENABLED: bool = true;

fn is_step(record: &Value) -> bool {
    matches!(record["kind"].as_str(), Some("step" | "step_retry"))
        || record.get("stopped_usage").is_some()
}

pub(super) fn prepare(module: &Module, session: &str, record: &mut Value) -> Result<(), Killed> {
    if !module.world.serves(groups::STEP_EVENTS) || !is_step(record) {
        return Ok(());
    }
    if record["kind"] == "step" {
        let step = module.sessions.lock().unwrap()[session]
            .run(record["run_id"].as_str().unwrap())
            .unwrap()
            .usage
            .steps;
        record["native_step_id"] = json!(format!("step-{step}"));
        // Model one hidden retry before the final attempt, without changing
        // the fake's transcript or aggregate usage.
        module.commit(session, json!({"kind": "step_retry", "run_id": record["run_id"], "native_step_id": record["native_step_id"], "native_attempt": 1}))?;
        record["native_attempt"] = json!(2);
    } else if record.get("stopped_usage").is_some() {
        let step = module.sessions.lock().unwrap()[session]
            .run(record["run_id"].as_str().unwrap())
            .unwrap()
            .usage
            .steps;
        record["native_step_id"] = json!(format!("step-{step}"));
        record["native_attempt"] = json!(1);
    }
    record["native_seq"] = json!(std::fs::metadata(&module.log).map(|m| m.len()).unwrap_or(0));
    let mut identity = [0; 16];
    getrandom::fill(&mut identity).expect("fake attempt identity entropy");
    let mut attempt_id = String::with_capacity(32);
    for byte in identity {
        use std::fmt::Write as _;
        write!(attempt_id, "{byte:02x}").expect("writing an identity to a string");
    }
    record["attempt_id"] = json!(attempt_id);
    record["native_incarnation"] = json!(module.sessions.lock().unwrap()[session].incarnation);
    record["native_session_ref"] = json!(cortexkit_role_llm_runner::session_ref(
        &cortexkit_role_llm_runner::SessionIdentity {
            runner: FAKE_RUNNER,
            harness: FAKE_HARNESS,
            session,
        }
    ));
    Ok(())
}

/// Whether committing `record` publishes a step event.
fn publishes(module: &Module, record: &Value) -> bool {
    module.world.serves(groups::STEP_EVENTS) && is_step(record)
}

pub(super) fn publish(module: &Module, session: &str, record: &Value, durable: bool) {
    if !publishes(module, record) {
        return;
    }
    if record["kind"] == "step_retry"
        && module.world.step_event_policy.granularity == "per_completed_step"
    {
        return;
    }
    let defects = &module.world.defects;
    let early = STEP_EVENT_DEFECTS_ENABLED && defects.step_events_before_durability;
    if durable == early {
        return;
    }
    let mut seq = record["native_seq"].as_u64().unwrap();
    if STEP_EVENT_DEFECTS_ENABLED && defects.step_events_wrong_position {
        seq += 1;
    }
    let position = StepRef::new(
        FAKE_RUNNER,
        record["native_session_ref"].as_str().unwrap(),
        record["native_incarnation"].as_str().unwrap(),
        seq,
    );
    let mut event = StepFinished::new(
        position,
        record["run_id"].as_str().unwrap(),
        record["native_step_id"].as_str().unwrap(),
        std::num::NonZeroU64::new(record["native_attempt"].as_u64().unwrap()).unwrap(),
        match record["kind"].as_str() {
            Some("step_retry") => "failed",
            Some("terminal") => "cancelled",
            _ => "completed",
        },
        FAKE_HARNESS,
        session,
        FAKE_PROVIDER,
        FAKE_MODEL,
        10,
        20,
    )
    .with_attempt_id(record["attempt_id"].as_str().unwrap());
    event.account_ref = Some(cortexkit_role_llm_runner::step_events::account_ref(
        "account-a",
        "credential-a",
    ));
    event.warm_up = Some(false);
    event.view_version = Some(0);
    event.tools_digest = Some("tools-a".into());
    event.system_digest = Some("system-a".into());
    event.signed_floor = Some("entry-a".into());
    if let Some(usage) = record.get("stopped_usage") {
        event.input_tokens = usage["input_tokens"].as_u64();
        event.output_tokens = usage["output_tokens"].as_u64();
        event.reasoning_tokens = usage["reasoning_tokens"].as_u64();
        event.estimated = serde_json::from_value(usage["estimated"].clone()).unwrap();
    }
    if module.world.step_event_policy.history_key == "harness" && record["kind"] == "step" {
        event = event.with_harness_step_ref(format!(
            "host-{}",
            record["native_step_id"].as_str().unwrap()
        ));
    }
    event
        .check()
        .expect("faithful event passes producer checks");
    let mut body = serde_json::to_value(event).unwrap();
    if defects.stopped_event_duplicates_estimate && record.get("stopped_usage").is_some() {
        let names = body["estimated"].as_array_mut().unwrap();
        names.push(names[0].clone());
    }
    if module.world.serves(groups::CACHE_POLICY) && defects.cache_policy != Some("missing_report") {
        body["cache"] = json!({"implicit":true,"warming":{"on":false,"stop_reason":"unsupported"}});
    }
    if STEP_EVENT_DEFECTS_ENABLED && defects.step_events_missing_attempt_id {
        body.as_object_mut().unwrap().remove("harness_step_ref");
        body.as_object_mut().unwrap().remove("attempt_id");
    }
    if STEP_EVENT_DEFECTS_ENABLED && defects.step_events_wrong_attempt_id {
        body["attempt_id"] = json!("wrong-durable-attempt");
    }
    if let Some(member) = defects.step_events_content_member {
        body[member] = json!("forbidden-content");
    }
    if let Some((member, value)) = defects.step_events_malformed_rewrite_member {
        body[member] = serde_json::from_str(value).unwrap();
    }
    if let Some(fallback) = defects
        .step_events_fallback
        .filter(|_| record["kind"] == "step")
    {
        body["fallback"] = serde_json::from_str(fallback).unwrap();
    }
    let publisher = if defects.step_events_wrong_publisher {
        "runner-b"
    } else {
        FAKE_RUNNER
    };
    let subject = format!("ck.account_a.live.{publisher}.step.finished.v1");
    let publication = PublishedStep::new(subject, body, durable);
    let mut all = module.world.step_publications.lock().unwrap();
    let events = all.entry(session.into()).or_default();
    events.push(publication.clone());
    if STEP_EVENT_DEFECTS_ENABLED && defects.step_events_duplicate {
        events.push(publication);
    }
}

pub(super) fn observe(
    module: &Module,
    session: &str,
) -> Result<StepEventObservation, HarnessError> {
    if module.world.defects.step_events_no_evidence {
        return Err(HarnessError::new(
            "native step-event observations are not implemented",
        ));
    }
    let log = std::fs::read_to_string(&module.log).map_err(|e| HarnessError::new(e.to_string()))?;
    let mut recorded = Vec::new();
    let mut offset = 0;
    for line in log.split_inclusive('\n') {
        // Decode only this session's records, as an empty one for the others.
        let record: Value = if log::header(line).session == session {
            serde_json::from_str(&log::record_of(&module.log, line)).unwrap()
        } else {
            Value::Null
        };
        if is_step(&record) {
            // Native position is the record's byte offset, independently read
            // from disk, not the seq the publishing code put in its event.
            let position = StepRef::new(
                FAKE_RUNNER,
                record["native_session_ref"].as_str().unwrap(),
                record["native_incarnation"].as_str().unwrap(),
                offset,
            );
            let mut step = RecordedStep::new(
                position,
                record["run_id"].as_str().unwrap(),
                record["native_step_id"].as_str().unwrap(),
                std::num::NonZeroU64::new(record["native_attempt"].as_u64().unwrap()).unwrap(),
                record["kind"] != "step_retry",
            )
            .with_attempt_id(record["attempt_id"].as_str().unwrap());
            if record["kind"] == "step" {
                step = step.with_harness_step_ref(format!(
                    "host-{}",
                    record["native_step_id"].as_str().unwrap()
                ));
            }
            recorded.push(step);
        }
        offset += line.len() as u64;
    }
    let published = module
        .world
        .step_publications
        .lock()
        .unwrap()
        .get(session)
        .cloned()
        .unwrap_or_default();
    Ok(StepEventObservation::new(recorded, published))
}
