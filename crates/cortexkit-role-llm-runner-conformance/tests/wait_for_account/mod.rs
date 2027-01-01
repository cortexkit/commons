//! Kit self-tests for the `wait_for_account` cases against the fake runner:
//! each case passes a conforming fake, reports `Inapplicable` when its group
//! or hook is missing, and rejects deliberately broken fakes by case name.

use super::*;
use cortexkit_role_llm_runner_conformance::{run_suite_with, SuiteOptions, SuiteProgress};

const PENDING_AWAIT: &str = "wait_for_account_pending_awaits";
const HEAD_WAITING: &str = "wait_for_account_head_waiting_send";
const DELIVERED_ONCE: &str = "wait_for_account_delivered_once";
const REPEAT_KEEPS: &str = "wait_for_account_repeat_keeps_first_decision";
const REPEAT_AFTER_REFUSAL: &str = "wait_for_account_repeat_after_refusal";
const ORDER: &str = "wait_for_account_order";
const ABSENT_REFUSES: &str = "wait_for_account_absent_refuses";
const FINAL: &str = "wait_for_account_final_refusals";
const INVALID: &str = "wait_for_account_invalid_refused";
const RETRACT: &str = "wait_for_account_retract";
const EXPIRES: &str = "wait_for_account_expires_at_ms";
const HOLD: &str = "wait_for_account_session_hold";
const FIRST_QUESTION: &str = "wait_for_account_first_question";
const FIRST_RESTART: &str = "wait_for_account_first_restart";
const FIRST_NONWAIT: &str = "wait_for_account_first_nonwait";
const FIRST_CASES: [&str; 3] = [FIRST_QUESTION, FIRST_RESTART, FIRST_NONWAIT];

const ALL_CASES: [&str; 12] = [
    PENDING_AWAIT,
    HEAD_WAITING,
    DELIVERED_ONCE,
    REPEAT_KEEPS,
    REPEAT_AFTER_REFUSAL,
    ORDER,
    ABSENT_REFUSES,
    FINAL,
    INVALID,
    RETRACT,
    EXPIRES,
    HOLD,
];

fn subject(declared: bool, defect: Option<(&'static str, &'static str)>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        wait_for_account: defect,
        ..Defects::default()
    });
    if declared {
        subject.capabilities.insert(Capability::WaitForAccount);
    } else {
        subject.capabilities.remove(&Capability::WaitForAccount);
    }
    subject.capabilities.extend([
        Capability::SendStatus,
        Capability::RunStatus,
        Capability::SessionHold,
        Capability::DeliveryOrder,
        Capability::Retract,
        Capability::RetentionClock,
    ]);
    subject.advertise_status = true;
    subject.account_wait_fixture = true;
    subject
}

async fn exercise_filtered(subject: &FakeSubject, only_wait_cases: bool) -> SuiteReport {
    let current = subject.current_case.clone();
    let options = SuiteOptions::new().with_progress(move |progress| match progress {
        SuiteProgress::CaseStarted { case, .. } => *current.lock().unwrap() = Some(*case),
        SuiteProgress::CaseFinished { .. } => *current.lock().unwrap() = None,
        _ => {}
    });
    let options = if only_wait_cases {
        options.only(|name| name.starts_with("wait_for_account_"))
    } else {
        options
    };
    let dir = tempfile::tempdir().unwrap();
    run_suite_with(subject, dir.path(), options).await.unwrap()
}

async fn exercise(subject: &FakeSubject) -> SuiteReport {
    exercise_filtered(subject, false).await
}

fn is_inapplicable(report: &SuiteReport, name: &str) -> bool {
    matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. }))
}

#[test]
fn wait_for_account_capability_and_registration() {
    assert_eq!(
        cortexkit_role_llm_runner::capabilities::WAIT_FOR_ACCOUNT,
        "wait_for_account"
    );
    assert_eq!(Capability::WaitForAccount.group(), Some("wait_for_account"));
    assert_eq!(Capability::WaitForAccount.name(), "wait_for_account");
    assert_eq!(
        Capability::from_group("wait_for_account"),
        Some(Capability::WaitForAccount)
    );
    assert!(Capability::GROUPS.contains(&Capability::WaitForAccount));

    let names = cases_of(&["wait_for_account_"]);
    assert_eq!(
        names.len(),
        ALL_CASES.len() + FIRST_CASES.len(),
        "{names:?}"
    );
    for name in ALL_CASES.into_iter().chain(FIRST_CASES) {
        assert!(names.contains(&name), "{name} is registered");
        let spec = CASES.iter().find(|spec| spec.name == name).unwrap();
        assert!(
            spec.requires.contains(&Capability::WaitForAccount),
            "{name}"
        );
    }
}

#[tokio::test]
async fn wait_for_account_cases_are_inapplicable_without_group() {
    let report = exercise(&subject(false, None)).await;
    for name in ALL_CASES.into_iter().chain(FIRST_CASES) {
        assert!(
            is_inapplicable(&report, name),
            "{name} without wait_for_account: {:?}",
            report.outcome(name)
        );
    }
    assert_none_failed_but(&report, &[]);

    // Also the default fake (no optional groups added) leaves them Inapplicable,
    // which existing whole-suite verdict tests rely on.
    let default_report = exercise(&FakeSubject::new(Defects::default())).await;
    for name in ALL_CASES {
        assert!(
            is_inapplicable(&default_report, name),
            "{name} on default fake: {:?}",
            default_report.outcome(name)
        );
    }
}

fn recording_subject(defect: Option<(&'static str, &'static str)>) -> FakeSubject {
    let mut reference = subject(true, defect);
    reference.capabilities.insert(Capability::RoutedAccounts);
    reference.fork_peer_errors = true;
    reference
}

#[tokio::test]
async fn wait_for_account_first_cases_accept_both_admission_orders() {
    for name in FIRST_CASES {
        let report = run_only(&recording_subject(None), name).await;
        assert!(
            matches!(
                report.outcome(name),
                Some(CaseOutcome::Passed | CaseOutcome::PassedWithInapplicableRule { .. })
            ),
            "{}",
            report.render()
        );
    }
    for name in [FIRST_QUESTION, FIRST_RESTART] {
        let report = run_only(&recording_subject(Some((name, "store_first"))), name).await;
        assert!(
            matches!(
                report.outcome(name),
                Some(CaseOutcome::PassedWithInapplicableRule { .. })
            ),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn wait_for_account_lost_answer_may_start_on_the_earlier_choice_but_no_refusal_may() {
    let lost = Some((FIRST_NONWAIT, "earlier_choice_when_lost"));
    let report = run_only(&recording_subject(lost), FIRST_NONWAIT).await;
    assert!(
        matches!(
            report.outcome(FIRST_NONWAIT),
            Some(CaseOutcome::Passed | CaseOutcome::PassedWithInapplicableRule { .. })
        ),
        "{}",
        report.render()
    );
    let refused = Some((FIRST_NONWAIT, "earlier_choice_against_refusal"));
    let report = run_only(&recording_subject(refused), FIRST_NONWAIT).await;
    assert!(
        failed(&report, FIRST_NONWAIT).contains("bypassed the first routing answer"),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn wait_for_account_first_cases_reject_retired_and_rekeyed_ids() {
    for (name, fault) in [
        (FIRST_QUESTION, "retired_id"),
        (FIRST_RESTART, "retired_after_restart"),
        (FIRST_NONWAIT, "rekeys_unanswered"),
    ] {
        let report = run_only(&recording_subject(Some((name, fault))), name).await;
        assert!(
            failed(&report, name).contains("rotated or went back to a retired admission_id"),
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn wait_for_account_cases_pass_on_faithful_fake() {
    let report = exercise(&subject(true, None)).await;
    for name in ALL_CASES {
        assert_feature_passed(&report, name);
    }
    assert_none_failed_but(&report, &[]);

    // Without send_status the cases follow a pending send by re-sending its
    // full body (§9.8) and still pass every rule.
    let mut no_status = subject(true, None);
    no_status.capabilities.remove(&Capability::SendStatus);
    let report = exercise(&no_status).await;
    for name in ALL_CASES {
        assert_feature_passed(&report, name);
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn wait_for_account_hold_accepts_structured_causes_on_held_sends() {
    let mut runner = subject(true, None);
    runner.capabilities.insert(Capability::Causes);
    let report = exercise_filtered(&runner, true).await;
    for name in ALL_CASES {
        assert_feature_passed(&report, name);
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn wait_for_account_hold_polls_for_a_delayed_waiting_send() {
    let report = exercise_filtered(
        &subject(true, Some((HOLD, "head_delayed_after_hold"))),
        true,
    )
    .await;
    assert_feature_passed(&report, HOLD);
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn wait_for_account_omitted_member_can_start_a_paused_run() {
    for case in [ABSENT_REFUSES, REPEAT_AFTER_REFUSAL] {
        for (variant, send_status) in [
            ("plain_run_pauses", true),
            ("plain_run_id_on_status", true),
            ("plain_run_id_on_status", false),
        ] {
            let mut runner = subject(true, Some((case, variant)));
            if !send_status {
                runner.capabilities.remove(&Capability::SendStatus);
            }
            let report = exercise_filtered(&runner, true).await;
            assert_feature_passed(&report, case);
            assert_none_failed_but(&report, &[]);
        }
    }
}

#[tokio::test]
async fn wait_for_account_hook_absence_keeps_only_hook_cases_inapplicable() {
    let mut no_hook = subject(true, None);
    no_hook.account_wait_fixture = false;
    let report = exercise(&no_hook).await;
    for name in ALL_CASES {
        if name == INVALID {
            assert_feature_passed(&report, name);
        } else {
            assert!(
                is_inapplicable(&report, name),
                "{name} without account-wait fixture: {:?}",
                report.outcome(name)
            );
        }
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn secondary_groups_gate_only_their_own_wait_for_account_cases() {
    let mut secondary = subject(true, None);
    secondary.capabilities.remove(&Capability::SessionHold);
    secondary.capabilities.remove(&Capability::Retract);
    let report = exercise(&secondary).await;
    for name in ALL_CASES {
        if matches!(name, HOLD | RETRACT) {
            assert!(
                is_inapplicable(&report, name),
                "{name} without its secondary group: {:?}",
                report.outcome(name)
            );
        } else {
            assert_feature_passed(&report, name);
        }
    }
    assert_none_failed_but(&report, &[]);
}

const FAULTS_A: [(&str, &str, &str); 8] = [
    (PENDING_AWAIT, "omits_awaits", "omitted send_awaits"),
    (
        PENDING_AWAIT,
        "starts_instead_of_waiting",
        "expected state pending",
    ),
    (PENDING_AWAIT, "drops_next_ms", "next_ms presence"),
    (
        HEAD_WAITING,
        "head_omits_waiting_send",
        "omitted waiting_send",
    ),
    (
        HEAD_WAITING,
        "head_shows_newest",
        "instead of the oldest waiting send",
    ),
    (
        HEAD_WAITING,
        "head_keeps_after_run",
        "still carries waiting_send",
    ),
    (
        DELIVERED_ONCE,
        "never_sends_when_free",
        "did not deliver and settle",
    ),
    (
        DELIVERED_ONCE,
        "sends_without_release",
        "expected state pending",
    ),
];

const FAULTS_B: [(&str, &str, &str); 8] = [
    (
        DELIVERED_ONCE,
        "sends_twice_when_free",
        "did not deliver and settle",
    ),
    (
        REPEAT_KEEPS,
        "repeat_reuse_error",
        "repeat without member was refused",
    ),
    (
        REPEAT_KEEPS,
        "repeat_loses_stored_member",
        "repeat answered a different state",
    ),
    (
        REPEAT_AFTER_REFUSAL,
        "refusal_sticks_on_repeat",
        "repeat with member after refusal was refused",
    ),
    (
        REPEAT_AFTER_REFUSAL,
        "refused_send_written",
        "wrote its prompt to the transcript",
    ),
    (
        ORDER,
        "refuse_later_plain",
        "later send without member behind a waiting send was refused",
    ),
    (
        ORDER,
        "later_plain_starts_ahead",
        "did not stay pending behind earlier send",
    ),
    (
        ORDER,
        "later_plain_waits_past_refusal",
        "stayed pending after its own run was refused",
    ),
];

const FAULTS_C: [(&str, &str, &str); 8] = [
    (
        ABSENT_REFUSES,
        "absent_accepts_pending",
        "did not get a run_id",
    ),
    (
        ABSENT_REFUSES,
        "absent_wrong_refusal_code",
        "not account_limit_exhausted",
    ),
    (FINAL, "final_waits_instead", "not refused"),
    (FINAL, "final_wrong_code", "not model_unknown"),
    (
        FINAL,
        "never_ends_on_change",
        "stayed pending after unchangeable cause",
    ),
    (INVALID, "accept_invalid_member", "not refused"),
    (INVALID, "invalid_wrong_field", "invalid_params"),
    (INVALID, "missing_id_wrong_code", "field: \"send_id\""),
];

const FAULTS_D: [(&str, &str, &str); 8] = [
    (RETRACT, "retract_not_retracted", "not retracted"),
    (
        RETRACT,
        "retract_still_sends",
        "went to the model after release",
    ),
    (EXPIRES, "ignores_expiry", "did not end expired"),
    (EXPIRES, "delivers_after_expiry", "not expired"),
    (
        HOLD,
        "runs_on_hold_when_account_frees",
        "during session_hold once account freed",
    ),
    (HOLD, "hold_off_still_held", "did not deliver and settle"),
    (HOLD, "head_shows_during_hold", "while the chat is on hold"),
    (
        HOLD,
        "hold_restarts_since",
        "a hold changed waiting_send.since_ms",
    ),
];

async fn assert_faults_fail_only_their_case(faults: &[(&'static str, &'static str, &'static str)]) {
    for &(case, fault, expected) in faults {
        let report = exercise_filtered(&subject(true, Some((case, fault))), true).await;
        let reason = failed(&report, case);
        assert!(
            reason.contains(expected),
            "{case} ({fault}): expected {expected:?} in failure reason, got:\n{reason}"
        );
        assert_none_failed_but(&report, &[case]);
    }
}

#[tokio::test]
async fn wait_for_account_defects_group_a_fail_only_their_case() {
    assert_faults_fail_only_their_case(&FAULTS_A).await;
}

#[tokio::test]
async fn wait_for_account_defects_group_b_fail_only_their_case() {
    assert_faults_fail_only_their_case(&FAULTS_B).await;
}

#[tokio::test]
async fn wait_for_account_defects_group_c_fail_only_their_case() {
    assert_faults_fail_only_their_case(&FAULTS_C).await;
}

#[tokio::test]
async fn wait_for_account_defects_group_d_fail_only_their_case() {
    assert_faults_fail_only_their_case(&FAULTS_D).await;
}

#[tokio::test]
async fn wait_for_account_omitted_member_rejects_paused_run_in_waiting_send() {
    assert_faults_fail_only_their_case(&[(
        ABSENT_REFUSES,
        "plain_run_shows_in_head",
        "appeared in session.head.waiting_send",
    )])
    .await;
}

#[tokio::test]
async fn wait_for_account_omitted_member_rejects_run_without_awaits() {
    assert_faults_fail_only_their_case(&[(
        REPEAT_AFTER_REFUSAL,
        "plain_run_omits_awaits",
        "did not report a lasting wait with awaits",
    )])
    .await;
}

#[tokio::test]
async fn wait_for_account_omitted_member_rejects_run_that_ends_before_release() {
    assert_faults_fail_only_their_case(&[(
        ABSENT_REFUSES,
        "plain_run_ends_early",
        "ended while the account was limited",
    )])
    .await;
}

#[tokio::test]
async fn wait_for_account_omitted_member_rejects_duplicate_prompt_after_release() {
    assert_faults_fail_only_their_case(&[(
        REPEAT_AFTER_REFUSAL,
        "plain_run_sends_twice",
        "wrote its prompt 2 times after release",
    )])
    .await;
}
