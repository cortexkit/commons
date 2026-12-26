use super::{reply_method::exercise, *};

const UNDECLARED: &str = "turn_end_stamp_read_undeclared_refused";
const HEAD: &str = "turn_end_stamp_head_plan_reply";
const MID_RUN: &str = "turn_end_stamp_mid_run_apply";
const NO_WORD: &str = "turn_end_stamp_no_word";

fn subject(declared: bool, defect: Option<(&'static str, &'static str)>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        turn_end_stamp: defect,
        ..Defects::default()
    });
    subject.turn_end_stamp_group = declared;
    // The groups that `turn_end_stamp` requires stay declared without it, so
    // the undeclared case meets a runner that knows words but no stamps.
    subject.reply_method_group = true;
    subject.capabilities.extend([
        Capability::Plans,
        Capability::PlanView,
        Capability::TurnEndWord,
        Capability::HostHistory,
        Capability::HistoryDisplay,
        Capability::LiveEvents,
        Capability::SessionChange,
    ]);
    subject
}

#[tokio::test]
async fn registered_cases_pass_for_correct_runners() {
    for declared in [true, false] {
        let report = exercise(&subject(declared, None)).await;
        let names = cases_of(&["turn_end_stamp_"]);
        assert_eq!(names.len(), 7);
        for name in names {
            if declared != (name == UNDECLARED) {
                assert_feature_passed(&report, name);
            } else {
                assert!(matches!(
                    report.outcome(name),
                    Some(CaseOutcome::Inapplicable { .. })
                ));
            }
        }
        assert_none_failed_but(&report, &[]);
    }
}

#[tokio::test]
async fn mid_run_case_is_inapplicable_when_no_apply_occurs() {
    let report = exercise(&subject(true, Some((MID_RUN, "no_riding_point")))).await;
    assert!(matches!(
        report.outcome(MID_RUN),
        Some(CaseOutcome::Inapplicable { reason }) if reason.contains("did not establish a riding point")
    ));
    assert_none_failed_but(&report, &[]);
}

/// The head case asks what the head says about the plan in force, not when a
/// plan comes into force.
#[tokio::test]
async fn head_case_accepts_a_refresh_applied_on_the_idle_session() {
    let report = exercise(&subject(true, Some((HEAD, "apply_when_idle")))).await;
    assert_feature_passed(&report, HEAD);
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn defective_runners_fail_only_the_named_case() {
    let read = "turn_end_stamp_read_opt_in";
    let row = "turn_end_stamp_display_row";
    for (name, fault, expected) in [
        (UNDECLARED, "accept_read", "not refused"),
        (read, "omit", "its turn_end_word \"sent\": got no member"),
        (read, "every_role", "non-assistant read entry carried"),
        (read, "without_opt_in", "leaked to the plain read"),
        (
            NO_WORD,
            "omit_null",
            "its turn_end_word null: got no member",
        ),
        (NO_WORD, "head_omits_null", "plan_reply was {}"),
        (row, "omit", "has turn_end_word None"),
        (row, "every_role", "expected None"),
        (
            "turn_end_stamp_run_started",
            "omit_run_started",
            "run_started did not carry",
        ),
        (HEAD, "head_serves_pending", "while the refresh is pending"),
        (
            HEAD,
            "todays_word",
            "its turn_end_word \"sent\": got \"finished\"",
        ),
        (MID_RUN, "omit_change", "turn_end_word_changed is missing"),
        (
            MID_RUN,
            "todays_word",
            "has turn_end_word Some(String(\"finished\")), expected Some(String(\"sent\"))",
        ),
    ] {
        let report = exercise(&subject(name != UNDECLARED, Some((name, fault)))).await;
        let reason = failed(&report, name);
        assert!(reason.contains(expected), "{name} ({fault}): {reason}");
        assert_none_failed_but(&report, &[name]);
    }
}
