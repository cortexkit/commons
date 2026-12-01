use cortexkit_role_llm_runner::{
    capabilities,
    describe::{check_describe, problem_names, DescribeProblem},
    PROVIDES, REQUIRED_OPS,
};
use serde_json::json;

fn describe(groups: &[&str]) -> serde_json::Value {
    let ops: Vec<&str> = REQUIRED_OPS
        .iter()
        .copied()
        .chain(
            capabilities::GROUPS
                .iter()
                .filter(|(group, _)| groups.contains(group))
                .flat_map(|(_, ops)| ops.iter().copied()),
        )
        .collect();
    json!({"majors":[{"version":PROVIDES,"ops":ops,"stability":"stable"}],"implementation_version":"test","capabilities":groups,"session_capabilities_from":"baseline"})
}

fn refuses_without_call_yield(groups: &[&str]) -> bool {
    check_describe(&describe(groups)).is_err_and(|problems| {
        problems.contains(&DescribeProblem::Undecodable(
            problem_names::HELD_RELEASE_WITHOUT_CALL_YIELD.into(),
        ))
    })
}

#[test]
fn held_release_requires_call_yield_by_name() {
    assert_eq!(capabilities::HELD_RELEASE, "held_release");
    assert_eq!(
        problem_names::HELD_RELEASE_WITHOUT_CALL_YIELD,
        "held_release_without_call_yield"
    );
    assert!(capabilities::GROUPS
        .iter()
        .any(|(group, _)| *group == capabilities::HELD_RELEASE));
    assert!(refuses_without_call_yield(&[capabilities::HELD_RELEASE]));
    // With call_yield present the held_release prerequisite is met, whatever
    // call_yield's own prerequisites report.
    assert!(!refuses_without_call_yield(&[
        capabilities::HELD_RELEASE,
        capabilities::CALL_YIELD,
    ]));
}
