//! Running the cases and computing the verdict.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::Instant,
};

use cortexkit_role_harness::{CrashDriver, RealKillVerdict};
use cortexkit_role_llm_runner::points;

use crate::{
    cases::{Case, Ending},
    crash::{self, CrashObservation},
    drive::Mint,
    progress::{SuiteOptions, SuiteProgress},
    report::{CaseOutcome, CaseReport, CaseSpec, SuiteReport, SuiteVerdict, CASES},
    retention,
    route::RunnerRoute,
    subject::{Capability, LlmRunnerSubject},
};

/// The run could not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupError {
    /// The work directory is not empty. Each run needs a fresh one, because
    /// a state root must start empty and session names are never reused.
    WorkDirNotEmpty(PathBuf),
    Io(String),
}

impl std::fmt::Display for SetupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WorkDirNotEmpty(path) => write!(f, "{} is not empty", path.display()),
            Self::Io(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for SetupError {}

/// Run every case against `subject`, with state roots under `work_dir`,
/// which must be empty or absent.
pub async fn run_suite<S>(subject: &S, work_dir: &Path) -> Result<SuiteReport, SetupError>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    run_suite_with(subject, work_dir, SuiteOptions::new()).await
}

/// [`run_suite`] with `options`, for example a progress callback that hears
/// about each case as it starts and ends. With [`SuiteOptions::new`] it is
/// exactly [`run_suite`].
pub async fn run_suite_with<S>(
    subject: &S,
    work_dir: &Path,
    mut options: SuiteOptions,
) -> Result<SuiteReport, SetupError>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    if work_dir
        .read_dir()
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
    {
        return Err(SetupError::WorkDirNotEmpty(work_dir.to_owned()));
    }
    std::fs::create_dir_all(work_dir.join("main"))
        .map_err(|e| SetupError::Io(format!("creating main: {e}")))?;
    let chosen: Vec<&CaseSpec> = CASES
        .iter()
        .filter(|spec| options.runs(spec.name))
        .collect();

    let mut driver = CrashDriver::new(subject);
    let mut declared: BTreeSet<Capability> = subject
        .capabilities()
        .into_iter()
        .filter(|capability| {
            !matches!(
                capability,
                Capability::KillAt(_) | Capability::CaseFixture(_)
            )
        })
        .collect();
    for declaration in driver.declared_points() {
        if let Some(point) = points::ALL
            .iter()
            .find(|point| **point == declaration.point.as_str())
        {
            declared.insert(Capability::KillAt(point));
        }
    }
    let mint = Mint::default();
    let main = driver
        .spawn(&work_dir.join("main"))
        .await
        .map_err(|e| format!("spawning the runner failed: {e}"));

    let mut crashes: BTreeMap<&'static str, Result<CrashObservation, String>> = BTreeMap::new();
    let mut cases = Vec::with_capacity(chosen.len());
    for (index, spec) in chosen.iter().copied().enumerate() {
        options.report(|| SuiteProgress::CaseStarted {
            case: spec.name,
            index,
            total: chosen.len(),
        });
        let started = Instant::now();
        let outcome = match gate(spec, &declared) {
            Some(outcome) => outcome,
            None => {
                let mode_gate = match &main {
                    Ok(handle) => {
                        crate::session_retention::inapplicable(
                            &Case {
                                subject,
                                handle,
                                declared: &declared,
                                mint: &mint,
                            },
                            spec.name,
                        )
                        .await
                    }
                    Err(_) => Ok(None),
                };
                let result = if subject.host_survives_restart()
                    && matches!(
                        spec.name,
                        "crash_at_DispatchIntent"
                            | "run_result_interrupted_not_cancelled"
                            | "interrupt_reason_shutdown_durable"
                            | "restart_resumes_drained_call"
                    ) {
                    Ok(Ending::Inapplicable(
                        "a surviving host can keep the tool call in flight across runner restarts"
                            .into(),
                    ))
                } else if let Err(error) = mode_gate {
                    Err(error)
                } else if let Ok(Some(reason)) = mode_gate {
                    Ok(Ending::Inapplicable(reason))
                } else if matches!(
                    spec.name,
                    "fork_answer_ask_id_replays" | "fork_answer_survives_restart"
                ) {
                    crate::fork_answer::restart(
                        subject,
                        &mut driver,
                        work_dir,
                        &declared,
                        &mint,
                        spec.name,
                    )
                    .await
                } else if spec.name.starts_with("restart_survival_") {
                    match &main {
                        Err(error) => Err(error.clone()),
                        Ok(handle) => {
                            crate::restart_survival::run(
                                &Case {
                                    subject,
                                    handle,
                                    declared: &declared,
                                    mint: &mint,
                                },
                                work_dir,
                                spec.name,
                            )
                            .await
                        }
                    }
                } else if spec.name == "plan_mid_run_apply_restart" {
                    match &main {
                        Err(error) => Err(error.clone()),
                        Ok(handle) => {
                            crate::plan_mid_run_apply::run(
                                &Case {
                                    subject,
                                    handle,
                                    declared: &declared,
                                    mint: &mint,
                                },
                                work_dir,
                            )
                            .await
                        }
                    }
                } else if spec.name == crate::mid_run_model::RESTART {
                    crate::mid_run_model::restart(subject, work_dir, &declared, &mint).await
                } else if spec.name == "session_hold_restart" {
                    crate::session_hold::restart(subject, work_dir, &declared, &mint).await
                } else if matches!(
                    spec.name,
                    crate::answer_check::RESTART | crate::answer_check::RESTART_FAILURE
                ) {
                    crate::answer_check::restart(
                        subject,
                        &mut driver,
                        work_dir,
                        &declared,
                        &mint,
                        spec.name,
                    )
                    .await
                } else if spec.name == crate::spend_declined::RECEIPT {
                    crate::spend_declined::receipt(subject, &mut driver, work_dir, &declared, &mint)
                        .await
                } else if spec.name == crate::card_withdrawal::RESTART {
                    crate::card_withdrawal::restart(
                        subject,
                        &mut driver,
                        work_dir,
                        &declared,
                        &mint,
                    )
                    .await
                } else if spec.name == crate::kept_items::RESTART {
                    crate::kept_items::restart(subject, &mut driver, work_dir, &declared, &mint)
                        .await
                } else if spec.name == crate::wait_for_account::FIRST_RESTART {
                    crate::wait_for_account::first_restart(
                        subject,
                        &mut driver,
                        work_dir,
                        &declared,
                        &mint,
                    )
                    .await
                } else if spec.name == crate::session_outline::RESTART {
                    crate::session_outline::restart(
                        subject,
                        &mut driver,
                        work_dir,
                        &declared,
                        &mint,
                    )
                    .await
                } else if spec.name == "pool_reset_survives_restart" {
                    crate::pool_reset::restart(subject, work_dir, &mint).await
                } else if spec.name == "input_token_cap_restart_between_episodes" {
                    crate::input_token_cap::restart(
                        subject,
                        &mut driver,
                        work_dir,
                        &declared,
                        &mint,
                    )
                    .await
                    .map(|()| Ending::Passed)
                } else if spec.name == "structured_output_frozen_across_restart" {
                    crate::structured_output::restart(subject, work_dir, &declared, &mint)
                        .await
                        .map(|()| Ending::Passed)
                } else if spec.name == "user_commands_outcome_unknown" {
                    crate::user_commands::crash_case(
                        subject,
                        &mut driver,
                        work_dir,
                        &declared,
                        &mint,
                    )
                    .await
                    .map(|()| Ending::Passed)
                } else if matches!(
                    spec.name,
                    "interrupt_reason_shutdown_durable" | "restart_resumes_drained_call"
                ) {
                    use crate::interrupt_reason::Drain;
                    let drain = if spec.name == "interrupt_reason_shutdown_durable" {
                        Drain::Zero
                    } else {
                        Drain::Ordinary
                    };
                    crate::interrupt_reason::shutdown(subject, work_dir, &declared, &mint, drain)
                        .await
                        .map(|()| Ending::Passed)
                } else if spec.name == crate::promote::REPLAY {
                    crate::promote::restart(subject, &mut driver, work_dir, &declared, &mint)
                        .await
                        .map(|()| Ending::Passed)
                } else if spec.name == crate::call_outcomes::RESTART {
                    match &main {
                        Err(error) => Err(error.clone()),
                        Ok(handle) => {
                            crate::call_outcomes::restart(
                                &Case {
                                    subject,
                                    handle,
                                    declared: &declared,
                                    mint: &mint,
                                },
                                &mut driver,
                                work_dir,
                            )
                            .await
                        }
                    }
                } else if matches!(
                    spec.name,
                    crate::post_tool_hooks::RESTART_KEPT | crate::post_tool_hooks::RESTART_LOST
                ) {
                    match &main {
                        Err(error) => Err(error.clone()),
                        Ok(handle) => {
                            crate::post_tool_hooks::restart(
                                &Case {
                                    subject,
                                    handle,
                                    declared: &declared,
                                    mint: &mint,
                                },
                                &mut driver,
                                work_dir,
                                spec.name,
                            )
                            .await
                        }
                    }
                } else if matches!(
                    spec.name,
                    crate::step_hooks::REPLACE_RESTART | crate::step_hooks::RUN_REMOVED_RESTART
                ) {
                    match &main {
                        Err(error) => Err(error.clone()),
                        Ok(handle) => {
                            let case = Case {
                                subject,
                                handle,
                                declared: &declared,
                                mint: &mint,
                            };
                            if spec.name == crate::step_hooks::REPLACE_RESTART {
                                crate::step_hooks::message_restart(&case, &mut driver, work_dir)
                                    .await
                            } else {
                                crate::step_hooks::acceptance_restart(&case, &mut driver, work_dir)
                                    .await
                            }
                        }
                    }
                } else if spec.name == crate::follow::RESEND_CASE
                    || spec.name == crate::follow::STATUS_CASE
                {
                    crate::follow::restart(
                        subject,
                        &mut driver,
                        work_dir,
                        &declared,
                        &mint,
                        spec.name,
                    )
                    .await
                    .map(|()| Ending::Passed)
                } else if matches!(
                    spec.name,
                    crate::billing_owner::RETURNED | crate::billing_owner::DOWN
                ) {
                    crate::billing_owner::restart(
                        subject,
                        &mut driver,
                        work_dir,
                        &declared,
                        &mint,
                        spec.name,
                    )
                    .await
                } else if spec.name == crate::attachments::UNDELIVERED_UPLOAD {
                    crate::attachments::undelivered_upload(
                        subject,
                        &mut driver,
                        work_dir,
                        &declared,
                        &mint,
                    )
                    .await
                } else if spec.name == crate::spending_unsettled::CHOICE_RESTART {
                    crate::spending_unsettled::restart(
                        subject,
                        &mut driver,
                        work_dir,
                        &declared,
                        &mint,
                    )
                    .await
                } else if spec.name == crate::follows_folder::BARRIER_RESTART {
                    crate::follows_folder::restart(subject, &mut driver, work_dir, &declared, &mint)
                        .await
                } else if spec.name == "session_retention_pending_durable" {
                    crate::session_retention::crash(
                        subject,
                        &mut driver,
                        work_dir,
                        &declared,
                        &mint,
                    )
                    .await
                } else if spec.name == "crash_at_RetentionTombstoned" {
                    retention::crash(subject, &mut driver, work_dir, &declared, &mint).await
                } else if let Some(point) = crash::point_of(spec.name) {
                    if !crashes.contains_key(point) {
                        let observed =
                            crash::observe(subject, &mut driver, work_dir, &declared, &mint, point)
                                .await;
                        crashes.insert(point, observed);
                    }
                    match &crashes[point] {
                        Err(error) => Err(format!("the {point} crash scenario failed: {error}")),
                        Ok(observed) => crash::check(spec.name, point, observed, &declared)
                            .map(|()| Ending::Passed),
                    }
                } else {
                    match &main {
                        Err(error) => Err(error.clone()),
                        Ok(handle) => {
                            Case {
                                subject,
                                handle,
                                declared: &declared,
                                mint: &mint,
                            }
                            .run(spec.name)
                            .await
                        }
                    }
                };
                match result {
                    Ok(Ending::Passed) => CaseOutcome::Passed,
                    Ok(Ending::PassedWithInapplicableRule(reason)) => {
                        CaseOutcome::PassedWithInapplicableRule { reason }
                    }
                    Ok(Ending::Inapplicable(reason)) => CaseOutcome::Inapplicable { reason },
                    Ok(Ending::Skipped { missing, reason }) => {
                        CaseOutcome::SkippedWithReason { missing, reason }
                    }
                    Err(reason) => CaseOutcome::Failed { reason },
                }
            }
        };
        options.report(|| SuiteProgress::CaseFinished {
            case: spec.name,
            outcome: outcome.clone(),
            elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        });
        cases.push(CaseReport {
            case: spec.name,
            requires: spec
                .requires
                .iter()
                .chain(spec.requires_any)
                .copied()
                .collect(),
            outcome,
        });
    }
    drop(main);

    let kills = driver.ledger().kills().to_vec();
    let mut failures: Vec<String> = cases
        .iter()
        .filter_map(|case| match &case.outcome {
            CaseOutcome::Failed { reason } => Some(format!("{}: {reason}", case.case)),
            _ => None,
        })
        .collect();
    match driver.ledger().verdict() {
        // The kills belong to cases that a run of some cases may leave out.
        _ if options.chooses() => failures.push(format!(
            "only {} of {} cases were chosen, so this run doesn't show whether the runner conforms",
            chosen.len(),
            CASES.len()
        )),
        RealKillVerdict::RealKillPresent => {}
        RealKillVerdict::NoKills => failures.push(
            "no kill was made in this run, and a run passes only when at least one kill ended a \
             real process"
                .to_owned(),
        ),
        RealKillVerdict::OnlySimulated => {
            let used: Vec<String> = kills
                .iter()
                .map(|kill| format!("{} by {}", kill.point, kill.mechanism))
                .collect();
            failures.push(format!(
                "no kill in this run ended a real process ({}), so the run cannot tell whether \
                 the runner keeps something only in memory",
                used.join(", ")
            ));
        }
    }
    let verdict = verdict(&cases, declared, failures);
    Ok(SuiteReport {
        cases,
        kills,
        verdict,
    })
}

fn verdict(
    cases: &[CaseReport],
    declared: BTreeSet<Capability>,
    failures: Vec<String>,
) -> SuiteVerdict {
    let skipped: BTreeSet<Capability> = cases
        .iter()
        .flat_map(|case| match &case.outcome {
            // No capability is missing, so only the case's name can show the gap.
            CaseOutcome::Skipped { missing } | CaseOutcome::SkippedWithReason { missing, .. }
                if missing.is_empty() =>
            {
                vec![Capability::CaseFixture(case.case)]
            }
            CaseOutcome::Skipped { missing } | CaseOutcome::SkippedWithReason { missing, .. } => {
                missing.clone()
            }
            _ => Vec::new(),
        })
        .collect();
    if !failures.is_empty() {
        SuiteVerdict::Failed { reasons: failures }
    } else if !skipped.is_empty() {
        SuiteVerdict::ConformingForDeclaredCapabilities {
            declared: declared.into_iter().collect(),
            skipped: skipped.into_iter().collect(),
        }
    } else {
        SuiteVerdict::Passed
    }
}

#[cfg(test)]
mod verdict_tests {
    use super::*;

    #[test]
    fn a_case_skipped_for_want_of_a_fixture_is_named_and_prevents_a_full_pass() {
        let skipped = |case, missing| CaseReport {
            case,
            requires: vec![],
            outcome: CaseOutcome::SkippedWithReason {
                missing,
                reason: "not run".into(),
            },
        };
        let report = |cases: Vec<CaseReport>| SuiteReport {
            verdict: verdict(&cases, BTreeSet::from([Capability::Queue]), vec![]),
            cases,
            kills: vec![],
        };
        let without_fixture = skipped("rich_ui_stamp_head_at_cursor", vec![]);
        let fixture = Capability::CaseFixture("rich_ui_stamp_head_at_cursor");

        let alone = report(vec![without_fixture.clone()]);
        assert_eq!(
            alone.verdict,
            SuiteVerdict::ConformingForDeclaredCapabilities {
                declared: vec![Capability::Queue],
                skipped: vec![fixture],
            }
        );
        assert!(alone.render().ends_with(
            "VERDICT conforming for declared capabilities: queue \
             (not run: fixture_for:rich_ui_stamp_head_at_cursor)\n"
        ));

        let beside_a_missing_capability = report(vec![
            without_fixture,
            skipped("retention_honoured", vec![Capability::RetentionClock]),
        ]);
        assert_eq!(
            beside_a_missing_capability.verdict,
            SuiteVerdict::ConformingForDeclaredCapabilities {
                declared: vec![Capability::Queue],
                skipped: vec![Capability::RetentionClock, fixture],
            }
        );
    }

    #[test]
    fn inapplicable_submit_variant_preserves_fully_conforming_verdict() {
        for streamed in [false, true] {
            let cases = [
                CaseReport {
                    case: "structured_output_sibling_never_dispatched",
                    requires: vec![Capability::StructuredOutput],
                    outcome: if streamed {
                        CaseOutcome::Inapplicable {
                            reason: "submit_streamed_siblings is declared".into(),
                        }
                    } else {
                        CaseOutcome::Passed
                    },
                },
                CaseReport {
                    case: "structured_output_streamed_siblings",
                    requires: vec![Capability::StructuredOutput],
                    outcome: if streamed {
                        CaseOutcome::Passed
                    } else {
                        CaseOutcome::Inapplicable {
                            reason: "submit_streamed_siblings is not declared".into(),
                        }
                    },
                },
            ];
            assert_eq!(
                verdict(
                    &cases,
                    BTreeSet::from([Capability::StructuredOutput]),
                    vec![]
                ),
                SuiteVerdict::Passed,
            );
        }
    }
}

/// The outcome of a case that cannot run against this subject: skipped
/// with what it lacks, or inapplicable. `None` when the case can run.
fn gate(spec: &CaseSpec, declared: &BTreeSet<Capability>) -> Option<CaseOutcome> {
    if spec.name.starts_with("tag_read_")
        && spec.name != "tag_read_undeclared"
        && !declared.contains(&Capability::TagRead)
    {
        return Some(CaseOutcome::Inapplicable {
            reason: "tag_read is not declared".into(),
        });
    }
    if spec.name == "tag_read_history_below_cut" && !declared.contains(&Capability::TagReadHistory)
    {
        return Some(CaseOutcome::Inapplicable {
            reason: "tag_read_history is not declared".into(),
        });
    }
    if spec.name.starts_with("notice_keep_")
        && spec.name != "notice_keep_undeclared"
        && !declared.contains(&Capability::NoticeKeep)
    {
        return Some(CaseOutcome::Inapplicable {
            reason: "notice_keep is not declared".into(),
        });
    }
    if spec.name.starts_with("account_route_") && !declared.contains(&Capability::AccountRoute) {
        return Some(CaseOutcome::Inapplicable {
            reason: "account_route is not declared".into(),
        });
    }
    if spec.name.starts_with("message_marks_") && !declared.contains(&Capability::MessageMarks) {
        return Some(CaseOutcome::Inapplicable {
            reason: "message_marks is not declared".into(),
        });
    }
    if spec.name.starts_with("notice_with_speaks_for_") {
        if !declared.contains(&Capability::MessageMarks) {
            return Some(CaseOutcome::Inapplicable {
                reason: "message_marks is not declared".into(),
            });
        }
        if spec.name != "notice_with_speaks_for_name_undeclared"
            && !declared.contains(&Capability::NoticeWithSpeaksFor)
        {
            return Some(CaseOutcome::Inapplicable {
                reason: "notice_with_speaks_for is not declared".into(),
            });
        }
    }
    if spec.name.starts_with("head_selection_") && !declared.contains(&Capability::HeadSelection) {
        return Some(CaseOutcome::Inapplicable {
            reason: "head_selection is not declared".into(),
        });
    }
    if spec.name.starts_with("finish_reason_") && !declared.contains(&Capability::FinishReason) {
        return Some(CaseOutcome::Inapplicable {
            reason: "finish_reason is not declared".into(),
        });
    }
    if spec.name == "step_liveness_shape" && !declared.contains(&Capability::StepLiveness) {
        return Some(CaseOutcome::Inapplicable {
            reason: "step_liveness is not declared".into(),
        });
    }
    if spec.name == "runner_enforced_cap" {
        for group in [Capability::MaxOutputTokens, Capability::FinishReason] {
            if !declared.contains(&group) {
                return Some(CaseOutcome::Inapplicable {
                    reason: format!("{} is not declared", group.name()),
                });
            }
        }
    }
    if spec.name.starts_with("archive_pruning_")
        && !declared.contains(&Capability::ArchivePrunesReasoning)
    {
        return Some(CaseOutcome::Inapplicable {
            reason: "archive_prunes_reasoning is not declared".into(),
        });
    }
    if spec.name.starts_with("block_order_") && !declared.contains(&Capability::BlockOrder) {
        return Some(CaseOutcome::Inapplicable {
            reason: "block_order is not declared".into(),
        });
    }
    if spec.name.starts_with("subscribe_lanes_") && !declared.contains(&Capability::SubscribeLanes)
    {
        return Some(CaseOutcome::Inapplicable {
            reason: "subscribe_lanes is not declared".into(),
        });
    }
    if matches!(
        spec.name,
        "step_events_stopped_step_estimated" | "run_usage_stopped_step_consistent"
    ) {
        if let Some(missing) = spec
            .requires
            .iter()
            .find(|required| !declared.contains(required))
        {
            return Some(CaseOutcome::Inapplicable {
                reason: format!("{} is not declared", missing.name()),
            });
        }
    }
    if matches!(
        spec.name,
        "session_retention_floor_describe"
            | "session_retention_floor"
            | "session_retention_release_hold"
            | "session_retention_release_after_idle"
            | "session_retention_zero_floor_drain"
            | "session_retention_release_expect_current"
            | "session_retention_release_expect_revision_changed"
            | "session_retention_release_expect_run_active"
            | "session_retention_release_expect_repeat"
            | "session_retention_release_expect_undeclared"
    ) && !declared.contains(&Capability::SessionRetention)
    {
        return Some(CaseOutcome::Inapplicable {
            reason: "session_retention is not declared".into(),
        });
    }
    let mut missing: Vec<Capability> = spec
        .requires
        .iter()
        .filter(|required| !declared.contains(required))
        .copied()
        .collect();
    if !spec.requires_any.is_empty() && !spec.requires_any.iter().any(|c| declared.contains(c)) {
        missing.extend(spec.requires_any);
    }
    if !missing.is_empty() {
        if spec.name.starts_with("kept_items_") {
            return Some(if !declared.contains(&Capability::KeptItems) {
                CaseOutcome::Inapplicable {
                    reason: "kept_items is not declared".into(),
                }
            } else if missing.contains(&Capability::ToolVersions) {
                CaseOutcome::Inapplicable {
                    reason: "tool_versions is not declared".into(),
                }
            } else {
                CaseOutcome::Skipped { missing }
            });
        }
        if spec.name.starts_with("follows_folder_") && declared.contains(&Capability::FollowsFolder)
        {
            // An unsupported probe of a declared group is a coverage gap, not
            // an inapplicable contract. For example, an idle-start probe needs
            // delivery_order, but the corresponding direct probe does not.
            return Some(CaseOutcome::Skipped { missing });
        }
        if spec.name == "media_only_send"
            || spec.name.starts_with("media_refs_")
            || spec.name.starts_with("tool_media_refs_")
            || spec.name.starts_with("sender_attribution_")
            || spec.name.starts_with("notices_")
            || spec.name.starts_with("cleared_ride_")
            || spec.name.starts_with("message_marks_")
            || spec.name.starts_with("notice_keep_")
            || spec.name.starts_with("tag_read_")
            || spec.name.starts_with("adopt_open_")
            || spec.name.starts_with("adopt_import_")
            || spec.name.starts_with("sender_succession_")
            || spec.name.starts_with("head_selection_")
            || spec.name.starts_with("cache_policy_")
            || spec.name.starts_with("session_class_")
            || spec.name.starts_with("session_hold_")
            || spec.name == "start_refused"
            || spec.name.starts_with("plan_view_")
            || spec.name.starts_with("turn_end_word_")
            || spec.name.starts_with("turn_end_stamp_")
            || spec.name.starts_with("on_spend_limit_")
            || spec.name == crate::refusal_causes::NAME
            || spec.name.starts_with("wait_for_account_")
            || spec.name.starts_with("session_outline_")
            || spec.name.starts_with("sealed_first_")
            || spec.name.starts_with("selected_turn_")
            || spec.name.starts_with("pool_reset_")
            || spec.name.starts_with("spend_check_wait_")
            || spec.name.starts_with("spending_unsettled_")
            || spec.name.starts_with("spending_key_")
            || spec.name == crate::spend_declined::OTHER_KEY
            || spec.name.starts_with("card_withdrawal_")
            || spec.name.starts_with("follows_folder_")
            || spec.name.starts_with("billing_owner_")
            || spec.name.starts_with("reply_method_")
            || spec.name.starts_with("keep_warm_")
            || spec.name.starts_with("live_ids_")
            || spec.name.starts_with("message_senders_")
            || spec.name.starts_with("read_display_facts_")
            || spec.name.starts_with("tool_routes_")
            || spec.name.starts_with("fork_tools_")
            || spec.name.starts_with(crate::post_tool_hooks::PREFIX)
            || spec.name.starts_with(crate::step_hooks::REPLACE)
            || spec.name.starts_with(crate::step_hooks::ACCEPTANCE)
            || spec.name.starts_with(crate::step_hooks::STRUCTURED)
            || spec.name.starts_with(crate::stopped_reply::PREFIX)
            || spec.name == crate::step_hooks::RESULT_LAST
            || spec
                .name
                .starts_with(crate::post_tool_hooks::saved_output::PREFIX)
            || matches!(
                spec.name,
                "queued_send_turn_receipt"
                    | "immediate_send_turn_receipt"
                    | "immediate_interrupt_turn_receipt"
                    | "immediate_idle_start_turn_receipt"
                    | "steer_list_receipt_waits_for_step"
            )
            || spec.name.starts_with("answer_check_")
            || spec.name == "delivery_order_datetime_samples"
            || spec.name == "delivery_deadline_retry_keeps_original_expiry"
        {
            return Some(CaseOutcome::Inapplicable {
                reason: format!(
                    "missing groups: {}",
                    missing
                        .iter()
                        .map(|capability| capability.name())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            });
        }
        return Some(CaseOutcome::Skipped { missing });
    }
    if !spec.requires_undeclared_any.is_empty()
        && spec
            .requires_undeclared_any
            .iter()
            .all(|c| declared.contains(c))
    {
        let names: Vec<String> = spec
            .requires_undeclared_any
            .iter()
            .map(|c| c.name())
            .collect();
        return Some(CaseOutcome::Inapplicable {
            reason: format!(
                "the subject declares every one of {}, so none is left to refuse",
                names.join(", ")
            ),
        });
    }
    None
}

#[cfg(test)]
mod cleared_ride_gate_tests {
    use super::*;

    #[test]
    fn cleared_ride_cases_do_not_add_missing_groups_to_the_verdict() {
        let cases: Vec<_> = CASES
            .iter()
            .filter(|spec| spec.name.starts_with("cleared_ride_"))
            .collect();
        assert_eq!(cases.len(), 7);
        for spec in cases {
            assert!(matches!(gate(spec, &BTreeSet::new()),
                Some(CaseOutcome::Inapplicable { reason }) if reason.starts_with("missing groups: ")));
            assert!(gate(spec, &spec.requires.iter().copied().collect()).is_none());
        }
    }
}

#[cfg(test)]
mod retention_gate_tests {
    #[test]
    fn archive_cases_are_not_applicable_without_the_group() {
        for spec in CASES
            .iter()
            .filter(|s| s.name.starts_with("archive_pruning_"))
        {
            assert!(
                matches!(
                    gate(spec, &BTreeSet::new()),
                    Some(CaseOutcome::Inapplicable { .. })
                ),
                "{}",
                spec.name
            );
            assert!(
                gate(spec, &spec.requires.iter().copied().collect()).is_none(),
                "{}",
                spec.name
            );
        }
    }
    use super::*;

    #[test]
    fn new_retention_cases_are_inapplicable_without_group() {
        for name in [
            "session_retention_floor_describe",
            "session_retention_floor",
            "session_retention_release_hold",
            "session_retention_release_after_idle",
            "session_retention_zero_floor_drain",
            "session_retention_release_expect_current",
            "session_retention_release_expect_revision_changed",
            "session_retention_release_expect_run_active",
            "session_retention_release_expect_repeat",
            "session_retention_release_expect_undeclared",
        ] {
            let spec = CASES.iter().find(|spec| spec.name == name).unwrap();
            assert!(
                matches!(
                    gate(spec, &BTreeSet::new()),
                    Some(CaseOutcome::Inapplicable { .. })
                ),
                "{name}"
            );
            assert!(
                gate(spec, &spec.requires.iter().copied().collect()).is_none(),
                "{name}"
            );
        }
    }
}

#[cfg(test)]
mod fork_answer_gate_tests {
    use super::*;

    #[test]
    fn fork_answer_cases_require_explicit_opt_in() {
        let mut checked = 0;
        for spec in CASES
            .iter()
            .filter(|spec| spec.name.starts_with("fork_answer_"))
        {
            let mut declared: BTreeSet<_> = spec
                .requires
                .iter()
                .copied()
                .filter(|cap| *cap != Capability::ForkAnswer)
                .collect();
            assert!(
                matches!(gate(spec,&declared),Some(CaseOutcome::Skipped { missing }) if missing==vec![Capability::ForkAnswer]),
                "{}",
                spec.name
            );
            declared.insert(Capability::ForkAnswer);
            assert!(gate(spec, &declared).is_none(), "{}", spec.name);
            checked += 1;
        }
        assert_eq!(checked, 20);
    }
}

#[cfg(test)]
mod optional_tool_gate_tests {
    use super::*;

    #[test]
    fn optional_tool_cases_without_groups_are_inapplicable() {
        let mut checked = 0;
        for spec in CASES.iter().filter(|spec| {
            (spec.name.starts_with("tool_routes_") || spec.name.starts_with("fork_tools_"))
                && !spec.requires.is_empty()
        }) {
            assert!(
                matches!(gate(spec, &BTreeSet::new()), Some(CaseOutcome::Inapplicable { reason })
                if reason.starts_with("missing groups:")),
                "{}",
                spec.name
            );
            let declared = spec.requires.iter().copied().collect();
            assert!(gate(spec, &declared).is_none(), "{}", spec.name);
            checked += 1;
        }
        assert_eq!(checked, 11);
    }
}
