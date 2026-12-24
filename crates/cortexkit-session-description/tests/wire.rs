use std::collections::BTreeSet;

use cortexkit_session_description::{
    errors, ops, role_kind, Agent, DescribeRequest, Program, Project, Refusal, Role, Scope,
    Session, SessionDescription, StepTransform, Subscription, PROVIDES, REQUIRED_OPS,
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};

fn load(name: &str) -> Value {
    let path = format!(
        "{}/test-vectors/session-description-v1/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn cases<'a>(file: &'a Value, key: &str) -> &'a [Value] {
    let cases = file[key].as_array().unwrap();
    assert!(!cases.is_empty(), "{key} is empty");
    cases
}

fn round_trip<T: DeserializeOwned + Serialize>(wire: &Value) -> T {
    let decoded: T = serde_json::from_value(wire.clone()).unwrap_or_else(|e| panic!("{wire}: {e}"));
    assert_eq!(&serde_json::to_value(&decoded).unwrap(), wire);
    decoded
}

/// Every member's path, list elements as `[]`.
fn member_paths(value: &Value, prefix: &str, paths: &mut BTreeSet<String>) {
    match value {
        Value::Object(members) => {
            for (name, member) in members {
                let path = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}.{name}")
                };
                member_paths(member, &path, paths);
                paths.insert(path);
            }
        }
        Value::Array(elements) => {
            for element in elements {
                member_paths(element, &format!("{prefix}[]"), paths);
            }
        }
        _ => {}
    }
}

/// `value` without one member each time, named by its path.
fn each_without_one_member(value: &Value) -> Vec<(String, Value)> {
    let mut found = Vec::new();
    match value {
        Value::Object(members) => {
            for (name, member) in members {
                let mut without = members.clone();
                without.remove(name);
                found.push((name.clone(), Value::Object(without)));
                for (path, changed) in each_without_one_member(member) {
                    let mut copy = members.clone();
                    copy.insert(name.clone(), changed);
                    found.push((format!("{name}.{path}"), Value::Object(copy)));
                }
            }
        }
        Value::Array(elements) => {
            for (index, element) in elements.iter().enumerate() {
                for (path, changed) in each_without_one_member(element) {
                    let mut copy = elements.clone();
                    copy[index] = changed;
                    found.push((format!("{index}.{path}"), Value::Array(copy)));
                }
            }
        }
        _ => {}
    }
    found
}

fn full_program_answer() -> SessionDescription {
    SessionDescription::new()
        .with_plan_id("1".repeat(64))
        .with_role(
            Role::new()
                .with_kind(role_kind::WORKER)
                .with_contract("example/worker.code@1")
                .with_package("example-package/coder", "1.4.0")
                .with_read_only(false),
        )
        .with_agent(Agent::new().with_agent_id("agent-one").with_name("Willow"))
        .with_project(
            Project::new()
                .with_project_id("project-one")
                .with_name("Garden planner"),
        )
        .with_session(
            Session::new()
                .with_runner("example-runner")
                .with_harness("example-harness")
                .with_session("session-one"),
        )
        .with_program(Program::new("run-one"))
        .with_step_transforms(vec![
            StepTransform::new(
                "command-check",
                vec![
                    Subscription::new("pre_tool", "refuse")
                        .with_phase("validate")
                        .with_tools(vec!["bash".into(), "write".into()]),
                    Subscription::new("post_tool", "pass"),
                ],
            ),
            StepTransform::new("example-notes", vec![Subscription::new("pre_user", "pass")]),
        ])
}

#[test]
fn names_on_the_wire() {
    assert_eq!(PROVIDES, "session-description/v1");
    assert_eq!(REQUIRED_OPS, [ops::SESSION_DESCRIBE]);
    assert_eq!(ops::SESSION_DESCRIBE, "session.describe");
    assert_eq!([role_kind::HEAD, role_kind::WORKER], ["head", "worker"]);
}

#[test]
fn requests_round_trip_and_malformed_ones_are_refused() {
    let file = load("requests.json");
    for case in cases(&file, "valid") {
        round_trip::<DescribeRequest>(&case["request"]);
    }
    for case in cases(&file, "invalid") {
        assert!(
            serde_json::from_value::<DescribeRequest>(case["request"].clone()).is_err(),
            "{}",
            case["name"]
        );
    }
    assert_eq!(
        serde_json::to_value(DescribeRequest::new(Scope::new("scope-one", 3)).with_plan_id("p"))
            .unwrap(),
        json!({"scope": {"ref": "scope-one", "epoch": 3}, "plan_id": "p"})
    );
}

#[test]
fn answers_round_trip_with_null_for_what_is_not_known() {
    let file = load("answers.json");
    for case in cases(&file, "answers") {
        round_trip::<SessionDescription>(&case["answer"]);
    }
    let nothing_known = serde_json::to_value(SessionDescription::new()).unwrap();
    assert_eq!(
        nothing_known,
        json!({"plan_id": null, "role": null, "agent": null, "project": null,
            "session": null, "program": null, "step_transforms": null})
    );
    assert_eq!(
        serde_json::to_value(Role::new()).unwrap(),
        json!({"kind": null, "contract": null, "package": null, "package_version": null, "read_only": null})
    );
}

#[test]
fn an_answer_that_leaves_out_any_member_is_refused() {
    let file = load("answers.json");
    let full = &file["missing_members_of"];
    let without: Vec<_> = each_without_one_member(full);
    assert!(without.len() > 20, "{}", without.len());
    for (path, answer) in without {
        assert!(
            serde_json::from_value::<SessionDescription>(answer).is_err(),
            "accepted an answer without {path}"
        );
    }
}

/// A new member in the types, free-form JSON above all, shows up here.
#[test]
fn the_types_have_exactly_the_listed_members() {
    let file = load("answers.json");
    let listed: BTreeSet<String> = cases(&file, "members")
        .iter()
        .map(|path| path.as_str().unwrap().to_owned())
        .collect();
    let full = full_program_answer();
    let mut found = BTreeSet::new();
    member_paths(&serde_json::to_value(&full).unwrap(), "", &mut found);
    assert_eq!(found, listed);
    assert_eq!(
        round_trip::<SessionDescription>(&file["missing_members_of"]),
        full
    );
}

#[test]
fn unknown_members_are_ignored_and_never_passed_on() {
    let file = load("answers.json");
    for case in cases(&file, "read_leniently") {
        assert!(case["answer"].to_string().contains("must not survive"));
        let read: SessionDescription = serde_json::from_value(case["answer"].clone()).unwrap();
        let passed_on = serde_json::to_value(&read).unwrap();
        assert_eq!(passed_on, case["read_as"], "{}", case["name"]);
        assert!(!passed_on.to_string().contains("must not survive"));
    }
}

#[test]
fn an_unknown_role_kind_is_kept() {
    let read: SessionDescription = round_trip(
        &cases(&load("answers.json"), "answers")
            .iter()
            .find(|case| case["name"] == "a role kind defined later")
            .unwrap()["answer"],
    );
    assert_eq!(read.role.unwrap().kind.as_deref(), Some("gardener"));
}

#[test]
fn refusals_have_their_retry_class() {
    let file = load("refusals.json");
    let mut codes = Vec::new();
    for case in cases(&file, "refusals") {
        let refusal: Refusal = round_trip(&case["refusal"]);
        assert_eq!(
            refusal.is_retryable(),
            case["retryable"],
            "{}",
            refusal.code
        );
        assert_eq!(errors::is_terminal(&refusal.code), !refusal.is_retryable());
        assert_eq!(refusal.retry_after_ms().is_some(), refusal.is_retryable());
        codes.push(refusal.code);
    }
    assert_eq!(codes, errors::CODES);

    let later = &file["unknown"];
    let refusal: Refusal = serde_json::from_value(later["refusal"].clone()).unwrap();
    assert_eq!(refusal.code, "code_of_a_later_version");
    assert!(!refusal.is_retryable());
    assert_eq!(
        serde_json::to_value(refusal.detail.unwrap()).unwrap(),
        later["read_detail_as"]
    );

    let built = [
        Refusal::invalid_params("scope.epoch", "scope.epoch must be an unsigned integer"),
        Refusal::scope_unknown(),
        Refusal::scope_epoch_stale(),
        Refusal::plan_unknown(),
        Refusal::not_ready(500),
    ];
    let wire: Vec<_> = cases(&file, "refusals")
        .iter()
        .map(|case| case["refusal"].clone())
        .collect();
    assert_eq!(serde_json::to_value(built).unwrap(), json!(wire));
}

#[test]
fn a_caller_that_may_not_ask_learns_nothing_about_a_ref() {
    let file = load("callers.json");
    let never_existed = serde_json::to_value(Refusal::scope_unknown()).unwrap();
    let may_ask = file["may_ask"].as_array().unwrap();
    let may_not_ask = file["may_not_ask"].as_array().unwrap();
    let mut refused = BTreeSet::new();
    for case in cases(&file, "cases") {
        let caller = &case["caller"];
        if may_not_ask.contains(caller) {
            assert_eq!(case["refusal"], never_existed, "{case}");
            refused.insert(caller.as_str().unwrap());
            continue;
        }
        assert!(may_ask.contains(caller), "{case}");
        let plain = case["scope"] == "live"
            && case["epoch"] == "current"
            && case["plan"] == "kept"
            && case["owner"] == "ready";
        assert_eq!(case["refusal"].is_null(), plain, "{case}");
        if case["scope"] != "live" {
            assert_eq!(case["refusal"], never_existed, "{case}");
        }
    }
    assert_eq!(refused.len(), may_not_ask.len());
}

#[test]
fn an_answer_is_constant_apart_from_names() {
    let file = load("constancy.json");
    let first: SessionDescription = round_trip(&file["first"]);
    for case in cases(&file, "later") {
        let later: SessionDescription = round_trip(&case["answer"]);
        assert_eq!(
            first.same_apart_from_names(&later),
            case["allowed"],
            "{}",
            case["name"]
        );
        assert_eq!(
            later.same_apart_from_names(&first),
            case["allowed"],
            "{}",
            case["name"]
        );
    }
}
