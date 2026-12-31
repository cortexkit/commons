//! Observe which calls a cancellation takes back at the tool provider.

use cortexkit_role_llm_runner::{
    capabilities as groups,
    describe::RoleDescribe,
    ops,
    run::{
        cancel_at, cancel_reason::PERSON_STOPPED, states, RunCancelReply, RunCancelRequest,
        RunState, RunStatus,
    },
    send::SendReply,
    stop_all::{StopAllReply, StopAllRequest},
};
use cortexkit_role_tool_provider::{result::held_reasons, withdraw::WithdrawArguments};
use serde_json::{json, Map};

use crate::{
    call_yield::CallYieldObservation,
    cases::{Case, Ending},
    drive::{
        call, call_key_well_formed, decode, expect_ok, head, run_result, wait_send_run, MAX_POLLS,
    },
    route::RunnerRoute,
    subject::{Capability, LlmRunnerSubject, Script, ScriptedPart, ScriptedTurn},
};

pub(crate) const RUNNING: &str = "run_cancel_withdraw_running_person_stopped";
pub(crate) const CONSENT: &str = "run_cancel_withdraw_consent_person_stopped";
pub(crate) const STOP_ALL: &str = "run_cancel_withdraw_stop_all_person_stopped";
pub(crate) const NO_REASON: &str = "run_cancel_withdraw_omits_unspecified_reason";
pub(crate) const UNKNOWN: &str = "run_cancel_withdraw_unknown_reason_is_not_person_stopped";
pub(crate) const BACKGROUND: &str = "run_cancel_withdraw_leaves_background_call";
pub(crate) const WAITING_BACKGROUND: &str = "run_cancel_withdraw_waiting_background_call";
pub(crate) const RETRY: &str = "run_cancel_withdraw_retries_without_reason_on_old_provider";

pub(crate) async fn run<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    name: &str,
) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    exercise(case, name)
        .await
        .map_err(|error| format!("{name}: {error}"))
}

async fn exercise<S: LlmRunnerSubject>(case: &Case<'_, S>, name: &str) -> Result<Ending, String>
where
    S::Route: RunnerRoute,
{
    let held = match name {
        CONSENT => Some(held_reasons::CONSENT),
        WAITING_BACKGROUND => Some(held_reasons::RUNNING),
        BACKGROUND | RUNNING | STOP_ALL | NO_REASON | UNKNOWN | RETRY => None,
        _ => return Err("unknown cancellation withdrawal case".into()),
    };
    let describe = case.checked_describe().await?;
    for group in [
        Some(groups::RUN_CANCEL),
        (name == STOP_ALL).then_some(groups::STOP_ALL),
        held.map(|_| groups::HELD_CALLS),
        (name == BACKGROUND).then_some(groups::CALL_YIELD),
    ]
    .into_iter()
    .flatten()
    {
        if !describe.declares(group) {
            return Ok(Ending::Inapplicable(format!(
                "the runner does not declare {group}"
            )));
        }
    }
    if matches!(
        name,
        RUNNING | CONSENT | STOP_ALL | WAITING_BACKGROUND | RETRY
    ) && case.subject.run_cancel_predates_person_stopped()
    {
        return Ok(Ending::Inapplicable(
            "adapter reports a runner from before 0.10.120".into(),
        ));
    }
    let transcript = case.declared.contains(&Capability::TranscriptReads);
    let result = case.declared.contains(&Capability::RunOps);
    let status = describe.declares(groups::RUN_STATUS);
    if name == BACKGROUND && !transcript && !result {
        return Ok(Ending::Inapplicable(
            "observing the person-sender session's opening run needs transcript_reads or run_ops"
                .into(),
        ));
    }
    if !transcript && !result && !status {
        return Ok(Ending::Inapplicable(
            "checking the cancelled state needs transcript_reads, run_ops or run_status".into(),
        ));
    }
    if name == BACKGROUND {
        return crate::call_yield::exercise(case, name, &describe).await;
    }

    let mut tool = case.mint.call(name);
    tool.hold = held.is_none();
    let session = case
        .open(
            name,
            Script {
                turns: vec![
                    ScriptedTurn::new(vec![ScriptedPart::ToolCall(tool.clone())]),
                    ScriptedTurn::new(vec![case.mint.text("after-call").0]),
                ],
            },
        )
        .await?;
    if !case
        .subject
        .install_call_yield(&session.name, &tool.arguments, false)
        .await
        .map_err(|e| e.to_string())?
    {
        return Ok(Ending::Inapplicable(
            "adapter supplies no scripted provider that records tool.withdraw".into(),
        ));
    }
    if name == RETRY
        && !case
            .subject
            .reject_tool_withdraw_reason(&session.name, &tool.arguments)
            .await
            .map_err(|e| e.to_string())?
    {
        return Ok(Ending::Inapplicable(
            "adapter supplies no scripted provider that refuses arguments.reason".into(),
        ));
    }
    if let Some(reason) = held {
        case.subject
            .install_held_reply(&session.name, &tool.arguments, reason)
            .await
            .map_err(|e| format!("installing the held-reply provider: {e}"))?;
    }
    let send_id = case.mint.next("send");
    let start: SendReply = decode(
        "session.send",
        expect_ok(
            "session.send",
            call(
                &session.route,
                ops::SESSION_SEND,
                crate::send_helpers::params(
                    case,
                    &session,
                    None,
                    "check this call",
                    &send_id,
                    &Map::new(),
                ),
            )
            .await?,
        )?,
    )?;
    let call_key = if held.is_some() {
        case.subject
            .await_held_reply(&tool.arguments)
            .await
            .map_err(|e| format!("observing the held reply: {e}"))?
    } else {
        case.subject
            .await_tool_call(&tool.arguments)
            .await
            .map_err(|e| format!("observing the running call: {e}"))?;
        case.subject
            .observe_call_yield(&session.name, &tool.arguments, &send_id)
            .await
            .map_err(|e| e.to_string())?
            .call_key
    };
    if !call_key_well_formed(&call_key) {
        return Err("the provider did not observe a well-formed call key".into());
    }
    if start.run_id.is_none()
        && !transcript
        && !result
        && !case.declared.contains(&Capability::SendStatus)
    {
        return Ok(Ending::Inapplicable("session.send did not name the run, and the runner does not declare send_status, transcript_reads or run_ops".into()));
    }
    let run_id = wait_send_run(
        case.subject,
        &session.route,
        case.declared,
        &send_id,
        &start,
    )
    .await?;
    if let Some(reason) = held {
        wait_held(case, &session.route, &run_id, &call_key, reason).await?;
    }
    if name == STOP_ALL {
        let request = StopAllRequest::new(case.mint.next("stop")).with_run_id(&run_id);
        let _: StopAllReply = decode(
            "session.stop_all",
            expect_ok(
                "session.stop_all",
                call(&session.route, ops::SESSION_STOP_ALL, json!(request)).await?,
            )?,
        )?;
    } else {
        let reason = match name {
            RUNNING | CONSENT | WAITING_BACKGROUND | RETRY => Some(PERSON_STOPPED),
            UNKNOWN => Some("future_reason"),
            _ => None,
        };
        cancel_run(&session.route, &describe, &run_id, reason).await?;
    }
    wait_cancelled(case, &session.route, &run_id, status).await?;
    let observed = case
        .subject
        .observe_call_yield(&session.name, &tool.arguments, &send_id)
        .await
        .map_err(|e| e.to_string())?;
    check_withdrawals(name, &call_key, &observed)?;
    Ok(Ending::Passed)
}

pub(crate) async fn cancel_run(
    route: &impl RunnerRoute,
    describe: &RoleDescribe,
    run_id: &str,
    reason: Option<&str>,
) -> Result<(), String> {
    let mut request = RunCancelRequest::new(run_id);
    // When role.describe does not list now, omit at to cancel immediately.
    if describe
        .run_cancel
        .as_ref()
        .is_some_and(|group| group.at.iter().any(|at| at == cancel_at::NOW))
    {
        request = request.with_at(cancel_at::NOW);
    }
    if let Some(reason) = reason {
        request = request.with_reason(reason);
    }
    let reply: RunCancelReply = decode(
        "run.cancel",
        expect_ok(
            "run.cancel",
            call(route, ops::RUN_CANCEL, json!(request)).await?,
        )?,
    )?;
    if reply != RunCancelReply::Ack {
        return Err(format!("run.cancel answered {reply:?}, not ack"));
    }
    Ok(())
}

pub(crate) async fn run_status(
    route: &impl RunnerRoute,
    run_id: &str,
) -> Result<RunStatus, String> {
    decode(
        "run.status",
        expect_ok(
            "run.status",
            call(route, ops::RUN_STATUS, json!({"run_id": run_id})).await?,
        )?,
    )
}

async fn wait_held<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    route: &S::Route,
    run_id: &str,
    call_key: &str,
    reason: &str,
) -> Result<(), String>
where
    S::Route: RunnerRoute,
{
    // A provider reply alone doesn't prove the runner has entered the wait.
    for _ in 0..MAX_POLLS {
        let status = run_status(route, run_id).await?;
        if status.run_state().is_terminal() {
            break;
        }
        if status
            .held_calls()
            .iter()
            .any(|call| call.call_key() == call_key && call.reason() == reason)
        {
            return Ok(());
        }
        case.subject.pause().await;
    }
    Err(format!(
        "the run never waited on call {call_key} held for {reason}"
    ))
}

pub(crate) async fn wait_cancelled<S: LlmRunnerSubject>(
    case: &Case<'_, S>,
    route: &S::Route,
    run_id: &str,
    has_status: bool,
) -> Result<(), String>
where
    S::Route: RunnerRoute,
{
    for _ in 0..MAX_POLLS {
        let state = if case.declared.contains(&Capability::RunOps) {
            Some(run_result(route, run_id).await?.state)
        } else if has_status {
            Some(run_status(route, run_id).await?.state)
        } else {
            head(route)
                .await?
                .last_run_state
                .filter(|last| last.run_id == run_id)
                .map(|last| last.state)
        };
        if let Some(state) = state.filter(|state| RunState::parse(state).is_terminal()) {
            return if state == states::CANCELLED {
                Ok(())
            } else {
                Err(format!("the run ended {state}, not cancelled"))
            };
        }
        case.subject.pause().await;
    }
    Err(format!("the run did not end within {MAX_POLLS} polls"))
}

pub(crate) fn check_withdrawals(
    name: &str,
    call_key: &str,
    observed: &CallYieldObservation,
) -> Result<(), String> {
    let requests = &observed.withdraw_requests;
    if name == RETRY {
        let [first, retry] = requests.as_slice() else {
            return Err(format!(
                "expected one tool.withdraw and one retry without reason, got {} requests",
                requests.len()
            ));
        };
        let mut original = first["arguments"].clone();
        let args: WithdrawArguments = decode("first tool.withdraw arguments", original.clone())?;
        if args.call_key != call_key || args.reason.as_deref() != Some(PERSON_STOPPED) {
            return Err(format!("expected first tool.withdraw for {call_key} with reason {PERSON_STOPPED}, got {args:?}"));
        }
        original
            .as_object_mut()
            .ok_or("tool.withdraw arguments must be an object")?
            .remove("reason");
        if retry["arguments"] != original {
            return Err(format!(
                "tool.withdraw retry must differ only by omitting reason, got {retry}"
            ));
        }
        return Ok(());
    }
    if matches!(name, RUNNING | CONSENT | STOP_ALL | WAITING_BACKGROUND) && requests.len() != 1 {
        return Err(format!(
            "expected one tool.withdraw for {call_key}, got {}",
            requests.len()
        ));
    }
    if name == BACKGROUND && !requests.is_empty() {
        return Err(format!(
            "tool.withdraw took back handed-back call {call_key}"
        ));
    }
    for request in requests {
        let args: WithdrawArguments =
            decode("tool.withdraw arguments", request["arguments"].clone())?;
        match name {
            RUNNING | CONSENT | STOP_ALL | WAITING_BACKGROUND
                if args.call_key != call_key || args.reason.as_deref() != Some(PERSON_STOPPED) =>
            {
                return Err(format!("expected tool.withdraw for {call_key} with reason {PERSON_STOPPED}, got {args:?}"));
            }
            NO_REASON if request["arguments"].get("reason").is_some() => {
                return Err(format!(
                    "tool.withdraw included a reason for a cancel without one: {args:?}"
                ));
            }
            UNKNOWN if args.reason.as_deref() == Some(PERSON_STOPPED) => {
                return Err(
                    "tool.withdraw treated an unknown cancel reason as person_stopped".into(),
                );
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        drive::Mint,
        fork_fake::{CallYieldFixture, CancelWithdrawBehavior as Behavior, Defects, FakeSubject},
    };
    use cortexkit_role_harness::CrashDriver;

    fn subject(behavior: Option<Behavior>, older: bool) -> FakeSubject {
        let mut fake = FakeSubject::new(Defects {
            cancel_withdraw: behavior,
            cancel_predates_person_stopped: older,
            declare_run_cancel_by_interrupt: true,
            stop_all: Some("none"),
            ..Defects::default()
        });
        fake.capabilities.extend([
            Capability::Plans,
            Capability::DeliveryOrder,
            Capability::Notices,
            Capability::MessageMarks,
            Capability::RunStatus,
            Capability::ReadDisplayFacts,
            Capability::HistoryDisplay,
            Capability::LiveEvents,
        ]);
        fake.advertise_status = true;
        fake.held_calls_group = true;
        fake.call_yield_fixture = Some(CallYieldFixture::CancelWithdrawWithYield);
        fake.cancel_step_boundary = !older;
        fake
    }

    async fn run_case(fake: &FakeSubject, name: &str) -> Result<Ending, String> {
        let declared = fake.capabilities();
        let mint = Mint::default();
        let root = tempfile::tempdir().unwrap();
        let mut driver = CrashDriver::new(fake);
        let handle = driver.spawn(root.path()).await.unwrap();
        Case {
            subject: fake,
            handle: &handle,
            declared: &declared,
            mint: &mint,
        }
        .run(name)
        .await
    }

    async fn rejects(name: &str, fault: Behavior, diagnostic: &str) {
        let error = run_case(&subject(Some(fault), false), name)
            .await
            .err()
            .expect("faulty runner passed");
        assert!(
            error.starts_with(&format!("{name}: ")) && error.contains(diagnostic),
            "{error}"
        );
    }

    #[tokio::test]
    async fn cancel_withdraw_cases_pass_against_faithful_runner() {
        for name in [
            RUNNING,
            CONSENT,
            STOP_ALL,
            NO_REASON,
            UNKNOWN,
            BACKGROUND,
            WAITING_BACKGROUND,
            RETRY,
        ] {
            let ending = run_case(&subject(None, false), name).await.unwrap();
            assert!(matches!(ending, Ending::Passed), "{name} did not pass");
        }
    }

    #[tokio::test]
    async fn cancel_withdraw_rejects_dropped_person_stop_reason() {
        rejects(RUNNING, Behavior::DropReason, "with reason person_stopped").await;
    }

    #[tokio::test]
    async fn cancel_withdraw_rejects_left_behind_consent_call() {
        rejects(CONSENT, Behavior::SkipConsent, "expected one tool.withdraw").await;
    }

    #[tokio::test]
    async fn cancel_withdraw_rejects_stop_all_without_person_stop_reason() {
        rejects(
            STOP_ALL,
            Behavior::StopAllWithoutReason,
            "with reason person_stopped",
        )
        .await;
    }

    #[tokio::test]
    async fn cancel_withdraw_rejects_invented_reason() {
        rejects(
            NO_REASON,
            Behavior::InventReason,
            "included a reason for a cancel without one",
        )
        .await;
    }

    #[tokio::test]
    async fn cancel_withdraw_rejects_unknown_reason_promoted_to_person_stop() {
        rejects(
            UNKNOWN,
            Behavior::UnknownAsPersonStopped,
            "treated an unknown cancel reason as person_stopped",
        )
        .await;
    }

    #[tokio::test]
    async fn cancel_withdraw_rejects_taking_back_background_call() {
        rejects(
            BACKGROUND,
            Behavior::WithdrawBackground,
            "took back handed-back call",
        )
        .await;
    }

    #[tokio::test]
    async fn cancel_withdraw_rejects_leaving_waiting_background_call() {
        rejects(
            WAITING_BACKGROUND,
            Behavior::SkipWaitingBackground,
            "expected one tool.withdraw",
        )
        .await;
    }

    #[tokio::test]
    async fn cancel_withdraw_rejects_missing_retry_after_reason_refusal() {
        rejects(
            RETRY,
            Behavior::SkipRetry,
            "expected one tool.withdraw and one retry without reason",
        )
        .await;
    }

    #[tokio::test]
    async fn cancel_withdraw_accepts_no_withdrawal_without_reason() {
        let fake = subject(Some(Behavior::OmitUnreasonedWithdrawal), false);
        assert!(matches!(
            run_case(&fake, NO_REASON).await.unwrap(),
            Ending::Passed
        ));
    }

    #[tokio::test]
    async fn cancel_withdraw_older_runner_skips_only_new_rules() {
        for name in [RUNNING, CONSENT, STOP_ALL, WAITING_BACKGROUND, RETRY] {
            let ending = run_case(&subject(None, true), name).await.unwrap();
            assert!(
                matches!(ending, Ending::Inapplicable(reason) if reason.contains("before 0.10.120")),
                "{name}"
            );
        }
        for name in [NO_REASON, UNKNOWN, BACKGROUND] {
            let ending = run_case(&subject(None, true), name).await.unwrap();
            assert!(matches!(ending, Ending::Passed), "{name} did not pass");
        }
    }

    #[tokio::test]
    async fn cancel_withdraw_held_cases_name_the_missing_group() {
        for name in [CONSENT, WAITING_BACKGROUND] {
            let mut fake = subject(None, false);
            fake.held_calls_group = false;
            let ending = run_case(&fake, name).await.unwrap();
            assert!(
                matches!(ending, Ending::Inapplicable(reason) if reason == "the runner does not declare held_calls"),
                "{name}"
            );
        }
    }

    #[tokio::test]
    async fn cancel_withdraw_background_case_names_missing_call_yield() {
        let mut fake = subject(None, false);
        fake.call_yield_fixture = Some(CallYieldFixture::CancelWithdraw);
        let ending = run_case(&fake, BACKGROUND).await.unwrap();
        assert!(
            matches!(ending, Ending::Inapplicable(reason) if reason == "the runner does not declare call_yield")
        );
    }
}
