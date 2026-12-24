use std::collections::BTreeSet;

use super::*;
use crate::{
    drive::Mint,
    fork_fake::{CallYieldFixture, Defects, FakeSubject, HookFault},
    CaseOutcome, CASES,
};
use cortexkit_role_harness::CrashDriver;

/// A fake that calls hooks before it cuts, with every surface and fixture the
/// cases can use.
fn hooking(fault: Option<(HookFault, &'static str)>) -> FakeSubject {
    let mut fake = FakeSubject::new(Defects::default());
    fake.hook_fault = fault;
    fake.held_calls_group = true;
    fake.output_refs_group = true;
    fake.advertise_status = true;
    fake.call_yield_fixture = Some(CallYieldFixture::OnePollLate);
    fake.capabilities.extend([
        Capability::ToolResultCut,
        Capability::ToolResultHooksFirst,
        Capability::Plans,
        Capability::DeliveryOrder,
        Capability::Notices,
        Capability::MessageMarks,
        Capability::RunStatus,
        Capability::ReadDisplayFacts,
        Capability::HostHistory,
        Capability::HistoryDisplay,
        Capability::LiveEvents,
        Capability::ClientMessageId,
        Capability::RunCause,
    ]);
    fake
}

fn cases() -> Vec<&'static str> {
    CASES
        .iter()
        .map(|spec| spec.name)
        .filter(|name| name.starts_with(PREFIX))
        .collect()
}

/// Run only the hook cases, each as the suite runs it.
async fn outcomes(fake: &FakeSubject) -> Vec<(&'static str, Check<Ending>)> {
    let declared: BTreeSet<Capability> = fake.capabilities();
    let mint = Mint::default();
    let work = tempfile::tempdir().unwrap();
    let mut driver = CrashDriver::new(fake);
    std::fs::create_dir_all(work.path().join("main")).unwrap();
    let handle = driver.spawn(&work.path().join("main")).await.unwrap();
    let case = Case {
        subject: fake,
        handle: &handle,
        declared: &declared,
        mint: &mint,
    };
    let mut outcomes = Vec::new();
    for name in cases() {
        let outcome = if matches!(name, RESTART_KEPT | RESTART_LOST) {
            restart(&case, &mut driver, work.path(), name).await
        } else {
            case.run(name).await
        };
        outcomes.push((name, outcome));
    }
    outcomes
}

#[tokio::test]
async fn a_runner_that_calls_hooks_first_passes_every_case() {
    let outcomes = outcomes(&hooking(None)).await;
    assert_eq!(outcomes.len(), 13);
    for (name, outcome) in outcomes {
        assert!(
            matches!(outcome, Ok(Ending::Passed)),
            "{name}: {:?}",
            outcome.err()
        );
    }
}

#[tokio::test]
async fn a_runner_that_drops_program_data_passes_the_hooks_first_cases() {
    let mut fake = hooking(None);
    fake.keeps_program_data = false;
    for (name, outcome) in outcomes(&fake).await {
        assert!(
            matches!(outcome, Ok(Ending::Passed)),
            "{name}: {:?}",
            outcome.err()
        );
    }
}

#[tokio::test]
async fn keeping_unwanted_program_data_fails_only_the_hooks_first_program_data_case() {
    let mut fake = hooking(Some((HookFault::KeepsProgramData, "program_data")));
    fake.keeps_program_data = false;
    for (name, outcome) in outcomes(&fake).await {
        if name == "tool_result_hooks_first_program_data" {
            assert!(
                matches!(&outcome, Err(reason) if reason.contains("but it stored structuredContent")),
                "{name}: {:?}",
                outcome.err()
            );
        } else {
            assert!(
                matches!(outcome, Ok(Ending::Passed)),
                "{name}: {:?}",
                outcome.err()
            );
        }
    }
}

#[tokio::test]
async fn each_faulty_runner_fails_exactly_its_case() {
    let mut wrong = Vec::new();
    for (fault, case, says) in [
        (
            HookFault::CutsFirst,
            "replaced_key",
            "the hook got blocks of",
        ),
        (
            HookFault::LogsRawReply,
            "replaced_key",
            "while the hook hasn't answered: the runner's store holds a piece",
        ),
        (
            HookFault::KeepsProgramData,
            "program_data",
            "holds a piece of the text that the hook removed",
        ),
        (
            HookFault::AlwaysDropsProgramData,
            "program_data",
            "without a replace: structuredContent is gone",
        ),
        (
            HookFault::SendsDataUnasked,
            "program_data",
            "a hook without reads_structured got program data",
        ),
        (
            HookFault::DropsDescriptor,
            "program_data",
            "output_refs descriptor disappeared",
        ),
        (HookFault::CutsAddedText, "added_text", "the stored cut is"),
        (
            HookFault::NotesBeforeHook,
            "short_replacement",
            "the stored cut is",
        ),
        (HookFault::NoBound, "hook_bound", "over 1048576"),
        (
            HookFault::CountsFromBound,
            "hook_bound",
            "the stored cut is",
        ),
        (
            HookFault::BoundsFirstOnly,
            "hook_bound_chain",
            "over 1048576",
        ),
        (
            HookFault::WithholdsUnderPass,
            "unavailable_pass",
            "the stored cut is None",
        ),
        (
            HookFault::PassesUnderRefuse,
            "unavailable_refuse",
            "holds a piece of the text that the hook removed",
        ),
        (
            HookFault::LateSkipsHooks,
            "late_result",
            "the late result reached no post_tool hook",
        ),
        (
            HookFault::LateSkipsHooks,
            "yielded_result",
            "the late result reached no post_tool hook",
        ),
        (
            HookFault::LogsRawReply,
            "restart_kept_reply",
            "the runner's store holds a piece",
        ),
        (
            HookFault::RunsToolAgain,
            "restart_kept_reply",
            "the tool ran 2 times",
        ),
        (
            HookFault::ForgetsKeptReply,
            "restart_kept_reply",
            "the hook was asked 1 times",
        ),
        (
            HookFault::RunsToolAgain,
            "restart_lost_reply",
            "the tool ran 2 times",
        ),
        (HookFault::JoinsParts, "without_hooks", "the stored cut is"),
    ] {
        for (name, outcome) in outcomes(&hooking(Some((fault, case)))).await {
            let as_expected = match &outcome {
                Ok(ending) => matches!(ending, Ending::Passed) && name != format!("{PREFIX}{case}"),
                Err(reason) => name == format!("{PREFIX}{case}") && reason.contains(says),
            };
            if !as_expected {
                wrong.push(format!("{fault:?} in {case}: {name}: {:?}", outcome.err()));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The suite reports the case's name, and a runner that hasn't adopted the
/// order keeps the verdict it had.
#[tokio::test]
async fn the_suite_names_the_case_and_leaves_other_runners_alone() {
    let run = |fake: FakeSubject| async move {
        let work = tempfile::tempdir().unwrap();
        crate::run_suite(&fake, work.path()).await.unwrap()
    };
    let name = "tool_result_hooks_first_replaced_key";
    let report = run(hooking(Some((HookFault::CutsFirst, "replaced_key")))).await;
    assert!(
        report.render().contains(&format!("FAIL {name}: ")),
        "{}",
        report.render()
    );

    let mut cutting = hooking(None);
    // The fake's call-yield fixture serves the hook case alone, not the
    // call_yield cases of a whole run.
    cutting.call_yield_fixture = None;
    cutting.claim_process_kill = true;
    cutting
        .capabilities
        .remove(&Capability::ToolResultHooksFirst);
    let report = run(cutting).await;
    for name in cases() {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason })
                if reason.contains("tool_result_hooks_first")),
            "{name}: {:?}",
            report.outcome(name)
        );
    }
    let crate::SuiteVerdict::ConformingForDeclaredCapabilities { skipped, .. } = report.verdict
    else {
        panic!("{}", report.render());
    };
    assert!(!skipped.contains(&Capability::ToolResultHooksFirst));
}

#[tokio::test]
async fn missing_fixtures_and_views_are_named_not_passed() {
    let mut fake = hooking(None);
    fake.hook_views = false;
    for (name, outcome) in outcomes(&fake).await {
        let searched = !name.contains("hook_bound")
            && !name.contains("added_text")
            && !name.contains("short_replacement")
            && !name.contains("unavailable_pass")
            && !name.contains("without_hooks");
        if name.contains("restart") {
            assert!(
                matches!(&outcome, Ok(Ending::Inapplicable(reason)) if reason.contains("kill_runner")),
                "{name}"
            );
        } else if searched {
            assert!(
                matches!(&outcome, Ok(Ending::PassedWithInapplicableRule(reason))
                    if reason.contains("session.entries, the runner's store")),
                "{name}: {:?}",
                outcome.err()
            );
        } else {
            assert!(matches!(outcome, Ok(Ending::Passed)), "{name}");
        }
    }
}

#[test]
fn parts_are_found_however_a_runner_joins_them() {
    let parts = ["kept\r\n", "\n[note]"];
    for joined in [
        "kept\r\n\n[note]",
        "kept\r\n\n\n[note]",
        "kept\r\n\r\n\n[note]",
    ] {
        assert!(same_parts(joined, &parts), "{joined:?}");
    }
    for other in ["kept\r\n[note]", "kept\r\n x\n[note]", "\nkept\r\n\n[note]"] {
        assert!(!same_parts(other, &parts), "{other:?}");
    }
}
