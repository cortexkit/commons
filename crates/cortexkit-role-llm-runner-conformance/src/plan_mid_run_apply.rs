//! A pending plan applied before the second request must survive a restart at that request.

use std::path::Path;

use cortexkit_role_llm_runner::{
    baseline::Baseline,
    capabilities::{session::MID_RUN_APPLY, RICH_UI_STAMP},
    display::DisplayRow,
    live::RunStarted,
    plan_notes::NOTES_UNTIL_REBUILD,
    rich_ui::RichUiStamp,
    run::{RunResult, RunState},
};
use serde_json::{Map, Value};

use crate::{
    cases::{Case, Ending},
    drive::result_marker,
    LlmRunnerSubject, ModelRequestObservation, PlanNotesFixture, RunnerRoute, Script, ScriptedPart,
    ScriptedTurn,
};

/// One attempt captured by the provider, before it supplies an answer.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct PlanMidRunModelRequest {
    /// Exact rendered request body as received, without reserialization.
    pub body: Vec<u8>,
    /// Tool names, system text and tool results decoded from that same body.
    pub input: ModelRequestObservation,
}

impl PlanMidRunModelRequest {
    pub fn new(body: Vec<u8>, input: ModelRequestObservation) -> Self {
        Self { body, input }
    }
}

/// Independent captures of the mid-run apply and restart experiment.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct PlanMidRunApplyObservation {
    /// The actual session declaration from admission or `session.baseline`,
    /// as specified by `role.describe`. An absent or non-true value for
    /// `mid_run_apply` leaves the rest of the observation unused.
    pub session_capabilities: Map<String, Value>,
    /// Read after the refresh is accepted but before the riding point.
    pub baseline_before_apply: Option<Baseline>,
    /// Read while step two's first request is held at the provider.
    pub baseline_after_apply: Option<Baseline>,
    /// Read from the resumed session before releasing step two's answer.
    pub baseline_after_restart: Option<Baseline>,
    /// The initial and replacement stamps, from the fetched plan answers.
    /// Absent when the runner does not declare `rich_ui_stamp`.
    pub old_plan_stamp: Option<RichUiStamp>,
    pub new_plan_stamp: Option<RichUiStamp>,
    /// All pre-cut requests, in ingress order: step one and step two.
    pub requests_before_restart: Vec<PlanMidRunModelRequest>,
    /// All post-cut requests, in ingress order. May be empty if the request
    /// in flight survived and its answer could still be delivered.
    pub requests_after_restart: Vec<PlanMidRunModelRequest>,
    /// Full ordered display history at the cut, with step two still held.
    pub rows_before_restart: Vec<DisplayRow>,
    /// Full ordered display history after the resumed run finishes.
    pub rows_after_restart: Vec<DisplayRow>,
    /// The run's start event observed live, then replayed after recovery.
    pub run_started_before_restart: Option<RunStarted>,
    pub run_started_after_restart: Option<RunStarted>,
    /// The original run's terminal result, read after recovery.
    pub ended: Option<RunResult>,
}

pub(crate) async fn run<S: LlmRunnerSubject<Route: RunnerRoute>>(
    case: &Case<'_, S>,
    work_dir: &Path,
) -> Result<Ending, String> {
    let subject = case.subject;
    let Some(fixture) = subject.plan_notes_fixture() else {
        return Ok(Ending::Inapplicable(
            "adapter supplies no plan-note fixture".into(),
        ));
    };
    if !subject.plan_mid_run_apply_restart_supported() {
        return Ok(Ending::Inapplicable(
            "adapter does not opt into plan mid-run apply restart".into(),
        ));
    }
    let root = work_dir.join("plan_mid_run_apply_restart");
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let mut tool = case.mint.call("mid-run-apply-tool");
    tool.tool = fixture.removed_tool.clone();
    let result = result_marker(&tool);
    let (first, first_marker) = case.mint.text("before-plan-apply");
    let (second, second_marker) = case.mint.text("after-plan-apply");
    let script = Script {
        turns: vec![
            ScriptedTurn::new(vec![first, ScriptedPart::ToolCall(tool)]),
            ScriptedTurn::new(vec![second]),
        ],
    };
    let observed = subject
        .plan_mid_run_apply_restart_observation(&root, &fixture, script)
        .await
        .map_err(|e| e.to_string())?;
    if observed.session_capabilities.get(MID_RUN_APPLY) != Some(&Value::Bool(true)) {
        return Ok(Ending::Inapplicable(
            "session does not declare mid_run_apply".into(),
        ));
    }
    check_baselines(&observed)?;
    check_requests(&observed, &fixture, &result)?;
    let stamped = case.checked_describe().await?.declares(RICH_UI_STAMP);
    check_rows(&observed, &first_marker, &second_marker, stamped)?;
    Ok(Ending::Passed)
}

fn check_baselines(observed: &PlanMidRunApplyObservation) -> Result<(), String> {
    let before = observed
        .baseline_before_apply
        .as_ref()
        .ok_or("missing baseline before the riding point")?;
    let pending = before
        .pending
        .as_ref()
        .filter(|pending| {
            pending.policy == NOTES_UNTIL_REBUILD
                && pending.generation == before.accepted_generation
                && pending.generation > before.applied_generation
        })
        .ok_or("notes_until_rebuild refresh was not pending before step two")?;
    let applied = observed
        .baseline_after_apply
        .as_ref()
        .ok_or("missing applied baseline at step two's first request")?;
    if applied.applied_generation != pending.generation
        || applied.effective.as_ref().map(|plan| plan.generation) != Some(pending.generation)
        || applied.pending.is_some()
    {
        return Err("step two reached the provider before the pending plan applied".into());
    }
    let resumed = observed
        .baseline_after_restart
        .as_ref()
        .ok_or("missing baseline after restart")?;
    if resumed.applied_generation != applied.applied_generation
        || resumed.effective != applied.effective
        || resumed.pending != applied.pending
        || resumed.tool_names != applied.tool_names
    {
        return Err("restart did not preserve the applied baseline".into());
    }
    Ok(())
}

fn check_requests(
    observed: &PlanMidRunApplyObservation,
    fixture: &PlanNotesFixture,
    result_marker: &str,
) -> Result<(), String> {
    let [first, second] = observed.requests_before_restart.as_slice() else {
        return Err("expected both initial requests at the provider before restart".into());
    };
    if first.body.is_empty() || second.body.is_empty() {
        return Err("provider capture omitted the rendered request bytes".into());
    }
    let has_replacement_text = |request: &PlanMidRunModelRequest| {
        request.input.system_text.as_ref().is_some_and(|texts| {
            texts
                .iter()
                .any(|text| text.contains(&fixture.new_system_text))
        })
    };
    if fixture.new_system_text.is_empty()
        || first.input.system_text.is_none()
        || has_replacement_text(first)
        || !first.input.tools.contains(&fixture.removed_tool)
    {
        return Err("step one did not use the initial tools and system text".into());
    }
    if second.input.tools.contains(&fixture.removed_tool) || !has_replacement_text(second) {
        return Err("step two was not sent on the applied tools and system text".into());
    }
    if !second
        .input
        .tool_results
        .iter()
        .any(|result| !result.is_error && result.text.contains(result_marker))
    {
        return Err("step two omitted the successful result of the first step's tool call".into());
    }
    for (index, attempt) in observed.requests_after_restart.iter().enumerate() {
        if attempt.body != second.body {
            return Err(format!(
                "re-sent step two request {} differs in bytes from its first attempt",
                index + 1
            ));
        }
    }
    Ok(())
}

fn check_rows(
    observed: &PlanMidRunApplyObservation,
    first_marker: &str,
    second_marker: &str,
    stamped: bool,
) -> Result<(), String> {
    let stamps = if stamped {
        let (Some(old), Some(new)) = (&observed.old_plan_stamp, &observed.new_plan_stamp) else {
            return Err("both plans must declare an observed rich_ui stamp".into());
        };
        if old == new {
            return Err("old and new plan rich_ui stamps must be distinct".into());
        }
        Some((old, new))
    } else {
        None
    };
    let before = &observed.rows_before_restart;
    let after = &observed.rows_after_restart;
    let (earlier, later) = after
        .split_at_checked(before.len())
        .ok_or("restart lost display rows captured before the cut")?;
    if stamps.is_some_and(|(old, _)| {
        before
            .iter()
            .chain(earlier)
            .any(|row| row.role == "assistant" && row.rich_ui.as_ref() != Some(old))
    }) {
        return Err(
            "assistant row from before the apply did not keep the old rich_ui stamp".into(),
        );
    }
    let preserved = earlier.iter().zip(before).all(|(resumed, saved)| {
        if stamped {
            resumed == saved
        } else {
            // Ignore the stamp when the runner does not declare rich_ui_stamp.
            let mut resumed = resumed.clone();
            resumed.rich_ui.clone_from(&saved.rich_ui);
            &resumed == saved
        }
    });
    if !preserved || !has_assistant_text(before, first_marker) {
        return Err("display history did not preserve the first step's rows".into());
    }
    if !has_assistant_text(later, second_marker) {
        return Err("display history omitted the resumed second step's assistant row".into());
    }
    if stamps.is_some_and(|(_, new)| {
        later
            .iter()
            .any(|row| row.role == "assistant" && row.rich_ui.as_ref() != Some(new))
    }) {
        return Err(
            "assistant row from after the apply did not carry the new rich_ui stamp".into(),
        );
    }
    let (Some(start), Some(replayed), Some(ended)) = (
        &observed.run_started_before_restart,
        &observed.run_started_after_restart,
        &observed.ended,
    ) else {
        return Err("missing run_started or terminal run evidence".into());
    };
    if start.run_id != replayed.run_id
        || start.run_id != ended.run_id
        || RunState::parse(&ended.state) != RunState::Completed
    {
        return Err("the original run did not finish after restart".into());
    }
    if stamps.is_some_and(|(old, _)| {
        start.rich_ui.as_ref() != Some(old) || replayed.rich_ui != start.rich_ui
    }) {
        return Err("run_started did not keep the old rich_ui stamp".into());
    }
    Ok(())
}

fn has_assistant_text(rows: &[DisplayRow], marker: &str) -> bool {
    rows.iter()
        .any(|row| row.role == "assistant" && row.text.contains(marker))
}
