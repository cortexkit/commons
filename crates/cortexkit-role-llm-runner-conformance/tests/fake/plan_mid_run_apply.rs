//! A two-step runner and model recorder for the kit's own restart-case tests.

use super::*;
use cortexkit_role_llm_runner_conformance::{
    rich_ui_stamp::{conflicting_stamp, fixture_stamp},
    wire::{
        baseline::{applied_by, EffectiveBaseline, PendingChange},
        display::{DisplayPart, DisplayRow, TextPart, ToolCallPart, ToolResultPart},
        live::RunStarted,
        plan_notes::NOTES_UNTIL_REBUILD,
    },
    PlanMidRunApplyObservation, PlanMidRunModelRequest, PlanNotesFixture,
};

fn receive(body: Vec<u8>) -> PlanMidRunModelRequest {
    let wire: Value = serde_json::from_slice(&body).unwrap();
    let mut input =
        ModelRequestObservation::new(serde_json::from_value(wire["tools"].clone()).unwrap());
    input.system_text = Some(serde_json::from_value(wire["system"].clone()).unwrap());
    if let Some(result) = wire.get("tool_result") {
        input.tool_results.push(ModelToolResultObservation::new(
            result["id"].as_str().unwrap(),
            false,
            None,
            result["text"].as_str().unwrap(),
        ));
    }
    PlanMidRunModelRequest::new(body, input)
}

pub(super) fn observe(
    defects: &Defects,
    stamped: bool,
    fixture: &PlanNotesFixture,
    script: Script,
) -> PlanMidRunApplyObservation {
    let mut observed = PlanMidRunApplyObservation::default();
    observed.session_capabilities.insert(
        groups::session::MID_RUN_APPLY.into(),
        json!(defects.plan_mid_run_apply_declared),
    );
    if !defects.plan_mid_run_apply_declared {
        return observed;
    }
    let defect = defects.plan_mid_run_apply;
    let [first, second] = script.turns.as_slice() else {
        unreachable!()
    };
    let [ScriptedPart::Text(early), ScriptedPart::ToolCall(call)] = first.parts.as_slice() else {
        unreachable!()
    };
    let [ScriptedPart::Text(late)] = second.parts.as_slice() else {
        unreachable!()
    };
    let old_stamp = stamped.then(fixture_stamp);
    let new_stamp = stamped.then(conflicting_stamp);
    let mut start = RunStarted::new("fake-plan-run");
    start.rich_ui = old_stamp.clone();
    let mut baseline = Baseline::new(Vec::new(), "original", vec![call.tool.clone()])
        .with_session_capabilities(observed.session_capabilities.clone());
    let old_text = "Initial system text";
    let first_request = json!({
        "tools": baseline.tool_names,
        "system": [old_text],
        "history": ["original first message"],
    });
    observed
        .requests_before_restart
        .push(receive(serde_json::to_vec(&first_request).unwrap()));
    let result_text = call.result.to_string();
    let mut early_row = DisplayRow::new(
        "assistant",
        vec![
            DisplayPart::Text(TextPart::new("early", early)),
            DisplayPart::ToolCall(ToolCallPart::new(
                "call",
                &call.tool_call_id,
                &call.tool,
                &call.arguments,
                None,
            )),
        ],
    );
    early_row.rich_ui = old_stamp.clone();
    let rows = vec![
        early_row,
        DisplayRow::new(
            "tool",
            vec![DisplayPart::ToolResult(ToolResultPart::new(
                "result",
                &call.tool_call_id,
                false,
                &result_text,
                vec![],
                None,
            ))],
        ),
    ];
    baseline = baseline.with_generations(1, 0).with_pending(PendingChange {
        generation: 1,
        policy: NOTES_UNTIL_REBUILD.into(),
    });
    observed.baseline_before_apply = Some(baseline.clone());

    let pending = baseline.pending.take().unwrap();
    baseline.tool_names = serde_json::from_value(fixture.plan["tools"].clone()).unwrap();
    baseline = baseline
        .with_generations(pending.generation, pending.generation)
        .with_effective(EffectiveBaseline {
            generation: pending.generation,
            applied_by: applied_by::FOLD.into(),
            manifest_digest: "replacement".into(),
        });
    let system = if defect == Some("old_surface") {
        old_text
    } else {
        fixture.plan["system_text"].as_str().unwrap()
    };
    let second_request = json!({
        "tools": baseline.tool_names,
        "system": [system],
        "history": ["rewritten first message", early],
        "tool_result": {"id": call.tool_call_id, "text": result_text},
    });
    observed
        .requests_before_restart
        .push(receive(serde_json::to_vec(&second_request).unwrap()));
    observed.baseline_after_apply = Some(baseline.clone());
    observed.rows_before_restart = rows.clone();
    observed.run_started_before_restart = Some(start.clone());
    observed.old_plan_stamp = old_stamp.clone();
    observed.new_plan_stamp = new_stamp.clone();

    let durable = serde_json::to_vec(&(baseline, rows, start)).unwrap();
    let (mut baseline, mut rows, mut start): (Baseline, Vec<DisplayRow>, RunStarted) =
        serde_json::from_slice(&durable).unwrap();
    match defect {
        Some("apply_lost") => baseline.applied_generation = 0,
        Some("effective_lost") => baseline.effective = None,
        Some("stamp_moved") => rows[0].rich_ui = new_stamp.clone(),
        Some("start_restamped") => start.rich_ui = new_stamp.clone(),
        _ => {}
    }
    observed.baseline_after_restart = Some(baseline);
    observed.run_started_after_restart = Some(start.clone());
    if defect != Some("no_resend") {
        let body = if defect == Some("retry_bytes_changed") {
            // Same decoded JSON, so comparing only decoded input would miss the change.
            serde_json::to_vec_pretty(&second_request).unwrap()
        } else {
            serde_json::to_vec(&second_request).unwrap()
        };
        observed.requests_after_restart.push(receive(body));
    }
    let mut late_row = DisplayRow::new(
        "assistant",
        vec![DisplayPart::Text(TextPart::new("late", late))],
    );
    late_row.rich_ui = if defect == Some("late_stale_stamp") {
        old_stamp
    } else {
        new_stamp
    };
    rows.push(late_row);
    observed.rows_after_restart = rows;
    observed.ended = Some(
        RunResult::new(start.run_id, RunState::Completed.as_str()).with_final_message(
            FinalMessage {
                ordinal: 3,
                mid: "late".into(),
                text: late.clone(),
            },
        ),
    );
    observed
}
