use super::*;
use crate::{
    drive::Mint,
    fork_fake::{Defects, FakeSubject, SaveFault},
    CaseOutcome, CASES,
};
use cortexkit_role_harness::CrashDriver;

/// A fake that saves outputs, with every fixture the cases can use.
fn saving(fault: Option<(SaveFault, &'static str)>) -> FakeSubject {
    let mut fake = FakeSubject::new(Defects::default());
    fake.save_fault = fault;
    fake.capabilities.extend([
        Capability::ToolResultCut,
        Capability::ToolResultHooksFirst,
        Capability::SavedOutput,
        Capability::SessionRetention,
        Capability::Plans,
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

async fn outcomes(fake: &FakeSubject) -> Vec<(&'static str, Check<Ending>)> {
    let declared: BTreeSet<Capability> = fake.capabilities();
    let mint = Mint::default();
    let work = tempfile::tempdir().unwrap();
    let mut driver = CrashDriver::new(fake);
    let handle = driver.spawn(work.path()).await.unwrap();
    let case = Case {
        subject: fake,
        handle: &handle,
        declared: &declared,
        mint: &mint,
    };
    let mut outcomes = Vec::new();
    for name in cases() {
        outcomes.push((name, case.run(name).await));
    }
    outcomes
}

#[tokio::test]
async fn a_runner_that_saves_outputs_passes_every_case() {
    let outcomes = outcomes(&saving(None)).await;
    assert_eq!(outcomes.len(), 7);
    for (name, outcome) in outcomes {
        assert!(
            matches!(outcome, Ok(Ending::Passed)),
            "{name}: {:?}",
            outcome.err()
        );
    }
}

#[tokio::test]
async fn each_faulty_runner_fails_exactly_its_case() {
    let faults = [
        (SaveFault::NoFile, "whole_text", "the call left []"),
        (SaveFault::CutText, "whole_text", "the file holds 51200"),
        (SaveFault::NoNote, "whole_text", "the note names"),
        #[cfg(unix)]
        (SaveFault::OpenRights, "whole_text", "has mode 644"),
        (
            SaveFault::OtherFolder,
            "whole_text",
            "isn't a file in the session's folder",
        ),
        (
            SaveFault::BeforeHooks,
            "text_after_hooks",
            "the saved output holds a piece",
        ),
        (
            SaveFault::KeepsEarlierFile,
            "same_call_replaces",
            "the file holds 41 bytes",
        ),
        (
            SaveFault::NumbersFiles,
            "same_call_replaces",
            "the same call again replaces its own file",
        ),
        (SaveFault::Always, "none_when_uncut", "must not be saved"),
        (
            SaveFault::Always,
            "none_without_reader",
            "must not be saved",
        ),
        (
            SaveFault::Always,
            "none_for_unkept_session",
            "must not be saved",
        ),
        (
            SaveFault::Always,
            "none_after_hook_bound",
            "must not be saved",
        ),
        (
            SaveFault::NamesNoFile,
            "none_without_reader",
            "the stored text",
        ),
    ];
    let mut wrong = Vec::new();
    for (fault, case, says) in faults {
        for (name, outcome) in outcomes(&saving(Some((fault, case)))).await {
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

/// The suite reports the case's name, and a runner without the group keeps the
/// verdict it had.
#[tokio::test]
async fn the_suite_names_the_case_and_leaves_other_runners_alone() {
    let run = |fake: FakeSubject| async move {
        let work = tempfile::tempdir().unwrap();
        crate::run_suite(&fake, work.path()).await.unwrap()
    };
    let report = run(saving(Some((SaveFault::CutText, "whole_text")))).await;
    assert!(
        report.render().contains("FAIL saved_output_whole_text: "),
        "{}",
        report.render()
    );

    let mut without = saving(None);
    without.capabilities.remove(&Capability::SavedOutput);
    let report = run(without).await;
    for name in cases() {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { reason })
                if reason.contains("saved_output")),
            "{name}: {:?}",
            report.outcome(name)
        );
    }
}

/// An adapter that declares the group and leaves its hooks out is told so.
#[tokio::test]
async fn a_missing_adapter_hook_is_named() {
    for (reader, says) in [
        (true, "saved_output_place doesn't say"),
        (false, "offer_output_read puts no tool"),
    ] {
        let mut fake = saving(None);
        fake.save_views = (reader, false);
        for (name, outcome) in outcomes(&fake).await {
            let error = outcome.err().unwrap_or_default();
            let says = if name.ends_with("none_without_reader") {
                "saved_output_place doesn't say"
            } else {
                says
            };
            assert!(error.contains(says), "{name}: {error}");
        }
    }
}
