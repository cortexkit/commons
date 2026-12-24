use std::collections::BTreeSet;

use cortexkit_role_harness::CrashDriver;

use super::{
    fake::{Fault, HookRunner},
    *,
};
use crate::{drive::Mint, runner::run_suite, Capability, CaseOutcome, SuiteVerdict, CASES};

fn cases(ours: fn(&str) -> bool) -> Vec<&'static str> {
    CASES
        .iter()
        .map(|spec| spec.name)
        .filter(|name| ours(name))
        .collect()
}

fn hook_case(name: &str) -> bool {
    name.starts_with(REPLACE)
        || name.starts_with(ACCEPTANCE)
        || name.starts_with(STRUCTURED)
        || name == RESULT_LAST
}

/// Run the cases that `ours` picks, each as the suite runs it.
pub(crate) async fn outcomes(
    fake: &HookRunner,
    ours: fn(&str) -> bool,
) -> Vec<(&'static str, Check<Ending>)> {
    let declared: BTreeSet<Capability> = fake.capabilities();
    let mint = Mint::default();
    let work = tempfile::tempdir().unwrap();
    let mut driver = CrashDriver::new(fake);
    let handle = driver.spawn(&work.path().join("main")).await.unwrap();
    let case = Case {
        subject: fake,
        handle: &handle,
        declared: &declared,
        mint: &mint,
    };
    let mut outcomes = Vec::new();
    for name in cases(ours) {
        let outcome = match name {
            REPLACE_RESTART => message_restart(&case, &mut driver, work.path()).await,
            RUN_REMOVED_RESTART => acceptance_restart(&case, &mut driver, work.path()).await,
            _ => case.run(name).await,
        };
        outcomes.push((name, outcome));
    }
    outcomes
}

/// Each fault fails its case with the words given, and no other case.
pub(crate) async fn check_faults(faults: &[(Fault, &'static str, &str)], ours: fn(&str) -> bool) {
    check_faults_with_program_data(faults, ours, true).await;
}

async fn check_faults_with_program_data(
    faults: &[(Fault, &'static str, &str)],
    ours: fn(&str) -> bool,
    keeps_program_data: bool,
) {
    let mut wrong = Vec::new();
    for (fault, case, says) in faults {
        let mut fake = HookRunner::new(Some((*fault, case)));
        fake.keeps_program_data = keeps_program_data;
        for (name, outcome) in outcomes(&fake, ours).await {
            let as_expected = match &outcome {
                Ok(ending) => matches!(ending, Ending::Passed) && name != *case,
                Err(reason) => name == *case && reason.contains(says),
            };
            if !as_expected {
                wrong.push(format!("{fault:?} in {case}: {name}: {:?}", outcome.err()));
            }
        }
    }
    for name in cases(ours) {
        if !faults.iter().any(|(_, case, _)| *case == name) {
            wrong.push(format!("{name} has no faulty runner"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

pub(crate) async fn check_passes(ours: fn(&str) -> bool) {
    for (name, outcome) in outcomes(&HookRunner::new(None), ours).await {
        assert!(
            matches!(outcome, Ok(Ending::Passed)),
            "{name}: {:?}",
            outcome.err()
        );
    }
}

#[tokio::test]
async fn a_correct_runner_passes_every_hook_case() {
    assert_eq!(cases(hook_case).len(), 21);
    check_passes(hook_case).await;
}

#[tokio::test]
async fn a_runner_that_drops_program_data_passes_the_structured_cases() {
    let mut fake = HookRunner::new(None);
    fake.keeps_program_data = false;
    let outcomes = outcomes(&fake, |name| name.starts_with(STRUCTURED)).await;
    assert_eq!(outcomes.len(), 4);
    for (name, outcome) in outcomes {
        assert!(
            matches!(outcome, Ok(Ending::Passed)),
            "{name}: {:?}",
            outcome.err()
        );
    }
}

#[tokio::test]
async fn each_faulty_runner_that_drops_program_data_fails_only_its_structured_case() {
    check_faults_with_program_data(
        &[
            (
                Fault::StoresDiscardedData,
                "hook_structured_replaced",
                "but it stored structuredContent",
            ),
            (
                Fault::WithholdsHookData,
                "hook_structured_replaced",
                "got the structured data not at all",
            ),
            (
                Fault::IgnoresTextReplacement,
                "hook_structured_replaced",
                "the stored text isn't what the hook made of it",
            ),
            (
                Fault::SendsDataUnasked,
                "hook_structured_not_asked_for",
                "a hook without reads_structured got structured",
            ),
            (
                Fault::UsesDataAsText,
                "hook_structured_not_asked_for",
                "the stored text changed although no hook changed the result",
            ),
            (
                Fault::TakesAnyData,
                "hook_structured_array_refused",
                "a replace_structured with [\"another\",\"shape\"] changed the stored result",
            ),
            (
                Fault::TakesAnyData,
                "hook_structured_null_refused",
                "a replace_structured with null changed the stored result",
            ),
        ],
        |name| name.starts_with(STRUCTURED),
        false,
    )
    .await;
}

#[tokio::test]
async fn each_faulty_hook_runner_fails_exactly_its_case() {
    let holds = "holds a piece of the text that the hook removed";
    let still_asked = "after the refresh took the hook away";
    check_faults(
        &[
            (Fault::LogsMessage, "pre_user_replace_everywhere", holds),
            (Fault::KeepsOriginals, "pre_user_replace_everywhere", holds),
            (
                Fault::ReadsOmitChangedBy,
                "pre_user_replace_everywhere",
                "session.read says changed_by []",
            ),
            (
                Fault::EventsOmitChangedBy,
                "pre_user_replace_everywhere",
                "message_started says changed_by []",
            ),
            (
                Fault::QueueKeepsText,
                "pre_user_replace_queued",
                "while the message waits: the runner's store holds a piece",
            ),
            (
                Fault::SteerSkipsHooks,
                "pre_user_replace_steer",
                "was asked 0 times about the message",
            ),
            (
                Fault::AsksAgain,
                "pre_user_replace_restart",
                "was asked 2 times about the message",
            ),
            (
                Fault::PlanOrder,
                "pre_user_replace_reduction_owner",
                "with another text than expected",
            ),
            (
                Fault::AdmitsUngranted,
                "pre_user_replace_ungranted_plan",
                "an ungranted replace on pre_user was answered",
            ),
            (
                Fault::AppliesUngranted,
                "pre_user_replace_ungranted_answer",
                "a disallowed answer under pass changed the message",
            ),
            (
                Fault::PassesUnderRefuse,
                "pre_user_replace_ungranted_answer",
                "a disallowed answer under refuse didn't end run",
            ),
            (
                Fault::DropsPicture,
                "pre_user_replace_picture",
                "only the texts change",
            ),
            (
                Fault::PlanOrder,
                RESULT_LAST,
                "a provider with a grant for the tool is asked after all others",
            ),
            (
                Fault::AppliedPlansHooks,
                "hooks_at_acceptance_removed",
                "it was still asked about 1 new messages and 1 results",
            ),
            (
                Fault::AppliesWholePlan,
                "hooks_at_acceptance_removed",
                "must stay as they were",
            ),
            (
                Fault::AppliedPlansHooks,
                "hooks_at_acceptance_added",
                "it was asked 0 times about the next message",
            ),
            (
                Fault::AcceptedPlanId,
                "hooks_at_acceptance_added",
                "the plan whose tools the model sees",
            ),
            (
                Fault::KeepsRunHooks,
                "hooks_at_acceptance_run_removed",
                still_asked,
            ),
            (Fault::KeepsRunHooks, RUN_REMOVED_RESTART, still_asked),
            (
                Fault::AsksAddedInRun,
                "hooks_at_acceptance_run_added",
                "was asked in the run that was going on",
            ),
            (
                Fault::KeepsRunGrants,
                "hooks_at_acceptance_run_grant_removed",
                "the refresh had taken the grant away",
            ),
            (
                Fault::IgnoresNarrowerTools,
                "hooks_at_acceptance_run_tools_narrowed",
                still_asked,
            ),
            (
                Fault::KeepsRunOps,
                "hooks_at_acceptance_run_ops_narrowed",
                "the refresh had taken the operation away",
            ),
            (
                Fault::KeepsToolsData,
                "hook_structured_replaced",
                "isn't what the hook made of it",
            ),
            (
                Fault::SendsDataUnasked,
                "hook_structured_not_asked_for",
                "a hook without reads_structured got structured",
            ),
            (
                Fault::TakesAnyData,
                "hook_structured_array_refused",
                "only an object can take the data's place",
            ),
            (
                Fault::TakesAnyData,
                "hook_structured_null_refused",
                "a replace_structured with null changed the stored result",
            ),
        ],
        hook_case,
    )
    .await;
}

#[tokio::test]
async fn an_adapter_without_the_fixtures_is_told_so() {
    let mut fake = HookRunner::new(None);
    fake.fixtures = false;
    for (name, outcome) in outcomes(&fake, hook_case).await {
        assert!(
            matches!(&outcome, Ok(Ending::Inapplicable(reason))
                if reason.contains("install_step_hooks")),
            "{name}: {:?}",
            outcome.err()
        );
    }
}

/// A runner without the groups keeps the verdict it had, and the suite names
/// each case and what it lacks.
#[tokio::test]
async fn the_suite_leaves_runners_without_the_groups_alone() {
    let mut fake = crate::fork_fake::FakeSubject::new(Default::default());
    fake.claim_process_kill = true;
    let work = tempfile::tempdir().unwrap();
    let report = run_suite(&fake, work.path()).await.unwrap();
    let new = |name: &str| hook_case(name) || name.starts_with(crate::stopped_reply::PREFIX);
    for name in CASES.iter().map(|spec| spec.name).filter(|name| new(name)) {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason })
                if reason.contains("missing groups")),
            "{name}: {:?}",
            report.outcome(name)
        );
    }
    let SuiteVerdict::ConformingForDeclaredCapabilities { skipped, .. } = &report.verdict else {
        panic!("{}", report.render());
    };
    for capability in [
        Capability::PreUserReplace,
        Capability::HooksAtAcceptance,
        Capability::HookStructured,
        Capability::StoppedReply,
    ] {
        assert!(!skipped.contains(&capability), "{capability:?}");
    }
}
