use super::{failed, run_only, run_suite_with, CaseOutcome, Defects, FakeSubject};
use crate::fake::subscribe_lanes::Fault;
use cortexkit_role_llm_runner_conformance::{Capability, SuiteOptions, SuiteReport, CASES};

const BROADCAST: &str = "subscribe_lanes_live_broadcast";
const SEQ: &str = "subscribe_lanes_seq";
const ATTACH: &str = "subscribe_lanes_attach_replay";
const DEFAULT: &str = "subscribe_lanes_both_and_default";
const INVALID: &str = "subscribe_lanes_invalid";
const OPTIONS: &str = "subscribe_lanes_display_options";
const SWITCH: &str = "subscribe_lanes_switch";
const NAMES: &[&str] = &[BROADCAST, SEQ, ATTACH, DEFAULT, INVALID, OPTIONS, SWITCH];

fn subject(fault: Option<Fault>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        subscribe_lanes: fault,
        ..Defects::default()
    });
    subject.capabilities.extend([
        Capability::LiveEvents,
        Capability::SubscribeLanes,
        Capability::LiveIds,
        Capability::BlockOrder,
        Capability::ReadDisplayFacts,
    ]);
    subject
}

async fn run(subject: &FakeSubject) -> SuiteReport {
    let root = tempfile::tempdir().unwrap();
    let options = SuiteOptions::new().only(|name| {
        name.starts_with("subscribe_lanes_") || name == "role_describe_groups_complete"
    });
    run_suite_with(subject, root.path(), options).await.unwrap()
}

fn passed(report: &SuiteReport, name: &str) {
    assert_eq!(
        report.outcome(name),
        Some(&CaseOutcome::Passed),
        "{name}: {}",
        report.render()
    );
}

#[tokio::test(start_paused = true)]
async fn subscribe_lanes_reference_passes_all_seven_cases() {
    assert_eq!(
        Capability::from_group("subscribe_lanes"),
        Some(Capability::SubscribeLanes)
    );
    let specs: Vec<_> = CASES
        .iter()
        .map(|spec| spec.name)
        .filter(|name| name.starts_with("subscribe_lanes_"))
        .collect();
    assert_eq!(specs, NAMES);
    let report = run(&subject(None)).await;
    for name in NAMES {
        passed(&report, name);
    }
    passed(&report, "role_describe_groups_complete");
}

#[tokio::test(start_paused = true)]
async fn subscribe_lanes_each_wrong_runner_fails_only_the_named_case() {
    for (fault, wanted, diagnostic) in [
        (Fault::LiveWords, BROADCAST, "non-control frame"),
        (Fault::SeqGap, SEQ, "rising by one"),
        (Fault::Snapshot, ATTACH, "non-control frame"),
        (Fault::DropAttachControl, ATTACH, "control records differ"),
        (
            Fault::ReversedLosesDisplay,
            DEFAULT,
            "did not replay display_reset",
        ),
        (
            Fault::AcceptDisplayOnly,
            INVALID,
            "was accepted instead of invalid_params naming lanes",
        ),
        (Fault::LiveId, OPTIONS, "message_started carries live_id"),
        (Fault::Order, OPTIONS, "tool_started carries order"),
        (
            Fault::DropSwitchControl,
            SWITCH,
            "switch from the last applied cursor: control records differ",
        ),
    ] {
        let report = run(&subject(Some(fault))).await;
        assert!(
            failed(&report, wanted).contains(diagnostic),
            "{wanted}: {}",
            report.render()
        );
        for &name in NAMES.iter().filter(|&&name| name != wanted) {
            passed(&report, name);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn subscribe_lanes_without_open_hook_reports_named_coverage_gaps_only_for_live_cases() {
    let report = run(&subject(Some(Fault::NoOpen))).await;
    for &name in NAMES {
        if [BROADCAST, SWITCH].contains(&name) {
            assert!(
                matches!(report.outcome(name), Some(CaseOutcome::SkippedWithReason { missing, reason })
                if missing.is_empty() && reason.contains("RunnerRoute::open_subscription")),
                "{}",
                report.render()
            );
        } else {
            passed(&report, name);
        }
    }
}

#[tokio::test]
async fn subscribe_lanes_undeclared_group_is_inapplicable_by_name() {
    let mut subject = subject(None);
    subject.capabilities.remove(&Capability::SubscribeLanes);
    let report = run(&subject).await;
    for name in NAMES {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Inapplicable {
                reason: "subscribe_lanes is not declared".into()
            })
        );
    }
}

#[tokio::test]
async fn subscribe_lanes_display_options_are_sent_only_when_declared() {
    let mut fake = subject(None);
    fake.capabilities.remove(&Capability::BlockOrder);
    passed(&run_only(&fake, OPTIONS).await, OPTIONS);
    let mut fake = subject(None);
    fake.capabilities.remove(&Capability::LiveIds);
    passed(&run_only(&fake, OPTIONS).await, OPTIONS);
    let mut fake = subject(None);
    fake.capabilities.remove(&Capability::LiveIds);
    fake.capabilities.remove(&Capability::BlockOrder);
    let report = run_only(&fake, OPTIONS).await;
    assert!(
        matches!(report.outcome(OPTIONS), Some(CaseOutcome::Inapplicable { reason }) if reason == "neither live_ids nor block_order is declared")
    );
}
