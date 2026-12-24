//! A step receipt's `ref` is the `mid` of the row that `session.read` serves.

use super::*;
use fake::StepRefFault;

const GUARANTEED_CASE: &str = "guaranteed_steer_never_pending_or_unknown";

/// A runner on which every case with a delivered steer runs, apart from the
/// case for runners without `run_ops`.
fn steering(fault: Option<StepRefFault>) -> FakeSubject {
    let mut subject = following(Defects {
        step_ref: fault,
        declare_message_senders: true,
        ..Defects::default()
    });
    subject.capabilities.extend([
        Capability::HostHistory,
        Capability::HistoryDisplay,
        Capability::ReadDisplayFacts,
        Capability::LiveEvents,
        Capability::ClientMessageId,
    ]);
    subject.head_sender_fixtures = true;
    subject
}

fn steering_without_run_ops(fault: Option<StepRefFault>) -> FakeSubject {
    let mut subject = steering(fault);
    subject.capabilities.remove(&Capability::RunOps);
    // The message_senders case expects the joining send to repeat the run id
    // of the first one, which a runner without run_ops leaves out.
    subject.head_sender_fixtures = false;
    subject
}

/// A runner on which every case with a delivered ride runs.
fn riding(fault: Option<StepRefFault>) -> FakeSubject {
    let mut subject = steering(fault);
    subject.capabilities.insert(Capability::Notices);
    subject.turn_system_cleared = true;
    subject.delivery_order_modes = Some(vec![
        "tool_result".into(),
        "turn_system".into(),
        "turn_system_cleared".into(),
        "steer".into(),
        "idle_start".into(),
    ]);
    subject
}

/// Every case that has a delivered steer in its hands, on [`steering`].
const STEER_CASES: &[&str] = &[
    GUARANTEED_CASE,
    RESEND_CASE,
    STATUS_CASE,
    STEER_WAITS_FOR_STEP,
    "send_promote_active_next_step",
    "message_senders_rows_name_their_sender",
];

/// The same on [`steering_without_run_ops`].
const STEER_CASES_WITHOUT_RUN_OPS: &[&str] = &[NO_RUN_OPS_STEER_CASE, STEER_WAITS_FOR_STEP];

/// Every case that asks for a ride's receipt, on [`riding`].
const RIDE_CASES: &[&str] = &[
    "delivery_order_first_possible_mode",
    "delivery_order_result_before_staging",
    "notices_no_transcript_entry",
    "cleared_ride_confirmed_route",
];

fn assert_all_passed(report: &FakeReport, cases: &[&str]) {
    for case in cases {
        assert_eq!(
            report.outcome(case),
            Some(&CaseOutcome::Passed),
            "{case}\n{}",
            report.render()
        );
    }
    assert_none_failed_but(report, &[]);
}

/// Each of `cases` fails with `says` in its reason, and no other case fails.
async fn fails_only(subject: &FakeSubject, cases: &[&str], says: &str) {
    let report = run(subject).await;
    for case in cases {
        let reason = failed(&report, case);
        assert!(reason.contains(says), "{case}: {reason}");
    }
    assert_none_failed_but(&report, cases);
}

#[tokio::test]
async fn step_ref_naming_the_steered_message_passes() {
    assert_all_passed(&run(&steering(None)).await, STEER_CASES);
    assert_all_passed(
        &run(&steering_without_run_ops(None)).await,
        STEER_CASES_WITHOUT_RUN_OPS,
    );
}

#[tokio::test]
async fn step_ref_naming_the_run_fails_every_case_with_a_delivered_steer() {
    let fault = Some(StepRefFault::SteerRunId);
    let says = "which is the id of the run, not the id of a stored row";
    fails_only(&steering(fault), STEER_CASES, says).await;
    fails_only(
        &steering_without_run_ops(fault),
        STEER_CASES_WITHOUT_RUN_OPS,
        says,
    )
    .await;
}

#[tokio::test]
async fn step_ref_naming_another_message_fails_every_case_with_a_delivered_steer() {
    let fault = Some(StepRefFault::SteerOtherRow);
    let says = "which is the mid of another row";
    fails_only(&steering(fault), STEER_CASES, says).await;
    fails_only(
        &steering_without_run_ops(fault),
        STEER_CASES_WITHOUT_RUN_OPS,
        says,
    )
    .await;
}

/// The steer's receipt is the same on every answer here, already while the
/// turn is held. Being stable isn't enough: it has to name the message.
#[tokio::test]
async fn step_ref_missing_or_unknown_on_an_early_receipt_fails_the_guaranteed_case() {
    for (receipt, says) in [
        (
            Delivered::new(delivered_as::STEP),
            "answered delivered as step without a ref",
        ),
        (
            Delivered::new(delivered_as::STEP).with_ref("not-a-mid"),
            "ref \"not-a-mid\", which is an id that no row of session.read has",
        ),
    ] {
        let mut subject = FakeSubject::new(Defects::default());
        subject.early_held_steer_receipt = Some(receipt);
        let report = run(&subject).await;
        let reason = failed(&report, GUARANTEED_CASE);
        assert!(reason.contains(says), "{reason}");
        assert_others_passed(&report, &[GUARANTEED_CASE]);
    }
}

#[tokio::test]
async fn step_ref_of_a_ride_naming_the_row_with_the_tool_result_passes() {
    let report = run(&riding(None)).await;
    assert_all_passed(&report, RIDE_CASES);
    assert_all_passed(&report, STEER_CASES);
}

#[tokio::test]
async fn step_ref_of_a_ride_naming_the_call_key_fails_every_ride_case() {
    fails_only(
        &riding(Some(StepRefFault::RideCallKey)),
        RIDE_CASES,
        "which is the call_key of the carrying call, not the id of a stored row",
    )
    .await;
}

#[tokio::test]
async fn step_ref_of_a_ride_still_missing_once_the_result_is_stored_fails_every_ride_case() {
    fails_only(
        &riding(Some(StepRefFault::RideMissing)),
        RIDE_CASES,
        "without a ref, but the tool result is stored",
    )
    .await;
}

#[tokio::test]
async fn step_ref_of_a_ride_changing_after_it_was_given_fails_every_ride_case() {
    fails_only(
        &riding(Some(StepRefFault::RideChanges)),
        RIDE_CASES,
        "step is final and never changes, ref included",
    )
    .await;
}
