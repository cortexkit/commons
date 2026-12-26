use super::*;

const EMPTY: &str = "pool_block_empty_roster_no_proof";
const PARAMS: &str = "pool_block_invalid_params_refused";
const CALLER: &str = "pool_block_unbound_callers_refused";
const RUNNER: &str = "pool_block_runner_no_proof";

#[tokio::test]
async fn pool_block_cases_pass_and_gate_on_capability() {
    for (subject, declared) in [
        (FakeSubject::new(Defects::default()), true),
        (FakeSubject::without_extensions(Defects::default()), false),
    ] {
        let report = run_suite(&subject).await;
        assert_eq!(report.verdict, SuiteVerdict::Passed, "{}", report.render());
        for name in [EMPTY, PARAMS, CALLER, RUNNER] {
            match report.outcome(name) {
                Some(CheckOutcome::Passed) if declared => {}
                Some(CheckOutcome::NotApplicable { reason }) if !declared => {
                    assert!(reason.contains("does not declare pool_block"));
                }
                other => panic!("{name} with declared={declared}: {other:?}"),
            }
        }
    }
}

#[tokio::test]
async fn pool_block_faulty_routers_fail_by_check_name() {
    for (fault, check, reason) in [
        (
            "pool_block_empty_blocked",
            EMPTY,
            "empty roster cannot prove a quota block",
        ),
        ("pool_block_duplicate_envelope", EMPTY, "top-level keys"),
        (
            "pool_block_duplicate_result",
            EMPTY,
            "duplicate result member",
        ),
        (
            "pool_block_false_delay",
            EMPTY,
            "only allowed when blocked is true",
        ),
        ("pool_block_account_detail", EMPTY, "unknown result member"),
        (
            "pool_block_ignore_caller",
            PARAMS,
            "not refused invalid_request",
        ),
        (
            "pool_block_accept_consumer",
            CALLER,
            "ordinary consumer was answered",
        ),
        (
            "pool_block_ignore_scope",
            CALLER,
            "project-bound coordination was answered",
        ),
        ("pool_block_refuse_runner", RUNNER, "was not answered"),
        (
            "pool_block_ignore_runner_scope",
            CALLER,
            "project-bound runner was answered",
        ),
        (
            "pool_block_trust_scope_owner",
            CALLER,
            "delegated scope owner was answered",
        ),
    ] {
        let defects = Defects {
            extension: Some(fault),
            ..Defects::default()
        };
        // The fake gives a runner the same wrong answer.
        let reds: &[&str] = if check == EMPTY {
            &[EMPTY, RUNNER]
        } else {
            &[check]
        };
        breaks_all(defects, reds, reason).await;
    }
}
