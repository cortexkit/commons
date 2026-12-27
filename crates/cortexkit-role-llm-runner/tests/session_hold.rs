use cortexkit_role_llm_runner::{
    awaits::{AwaitCause, AwaitPerson, RunAwaits},
    capabilities,
    describe::{check_describe, DescribeProblem},
    fork_answer::ForkAccountHeldDetail,
    ops,
    run::RunReason,
    send::{SendReply, REASON_START_REFUSED},
    session_hold::{
        apply, check_request, SessionHoldReply, SessionHoldRequest, SessionHoldState, MAX_REV,
    },
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};

fn sample() -> Value {
    serde_json::from_str(include_str!(
        "../test-vectors/llm-runner-v1/session-hold.json"
    ))
    .unwrap()
}

fn round_trip<T: DeserializeOwned + Serialize>(value: &Value) -> T {
    let decoded: T = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(&serde_json::to_value(&decoded).unwrap(), value);
    decoded
}

#[test]
fn session_hold_revision_and_open_words() {
    let v = sample();
    let request: SessionHoldRequest = round_trip(&v["hold_request"]);
    let answer: SessionHoldReply = round_trip(&v["hold_answer"]);
    let (state, changed) = apply(&SessionHoldState::new(false, 0), &request);
    assert!(changed);
    assert_eq!(state, answer.state);
    assert_eq!(
        apply(&state, &round_trip(&v["old_request"])),
        (state.clone(), false)
    );
    assert_eq!(
        apply(
            &state,
            &SessionHoldRequest::new(false, request.rev).with_reason("stale_reason")
        ),
        (state.clone(), false)
    );
    let (awake, changed) = apply(&state, &round_trip(&v["wake_request"]));
    assert!(changed);
    assert_eq!(
        SessionHoldReply::new(awake, 0),
        round_trip(&v["wake_answer"])
    );
    let other = json!({"on":true,"rev":MAX_REV - 1,"reason":"quiet_hours_2"});
    let decoded = check_request(other.as_object().unwrap()).unwrap();
    assert_eq!(decoded, round_trip(&other));
    assert_eq!(
        apply(&state, &decoded).0.reason.as_deref(),
        Some("quiet_hours_2")
    );
}

#[test]
fn session_hold_names_each_invalid_member() {
    for (field, body) in [
        ("on", json!({"rev":1})),
        ("on", json!({"on":"true","rev":1})),
        ("rev", json!({"on":true})),
        ("rev", json!({"on":true,"rev":-1})),
        ("rev", json!({"on":true,"rev":1.0})),
        ("reason", json!({"on":true,"rev":1,"reason":null})),
        ("reason", json!({"on":true,"rev":1,"reason":""})),
        (
            "reason",
            json!({"on":true,"rev":1,"reason":"Not Snake Case"}),
        ),
        ("reason", json!({"on":true,"rev":1,"reason":"a".repeat(65)})),
        (
            "session_id",
            json!({"on":true,"rev":1,"session_id":"invented"}),
        ),
    ] {
        assert_eq!(check_request(body.as_object().unwrap()), Err(field.into()));
        assert!(serde_json::from_value::<SessionHoldRequest>(body).is_err());
    }
}

#[test]
fn session_hold_discovery_pairs_operation_and_group() {
    let mut describe = json!({"majors":[{"version":"llm-runner/v1","ops":["role.describe","session.baseline","session.hold"],"stability":"alpha"}],"implementation_version":"example","capabilities":["session_hold"],"session_capabilities_from":"admission"});
    assert!(check_describe(&describe)
        .unwrap()
        .declares(capabilities::SESSION_HOLD));
    let ops = describe["majors"][0]["ops"].as_array_mut().unwrap();
    let hold_op = ops.pop().unwrap();
    assert_eq!(
        check_describe(&describe),
        Err(vec![DescribeProblem::GroupIncomplete {
            capability: capabilities::SESSION_HOLD,
            op: ops::SESSION_HOLD
        }])
    );
    describe["majors"][0]["ops"]
        .as_array_mut()
        .unwrap()
        .push(hold_op);
    describe["capabilities"] = json!([]);
    assert_eq!(
        check_describe(&describe),
        Err(vec![DescribeProblem::Undecodable(
            "session_hold_op_without_group".into()
        )])
    );
}

#[test]
fn session_hold_pending_wait_and_pre_step_refusal_round_trip() {
    let v = sample();
    let held: SendReply = round_trip(&v["hold_wait"]);
    assert_eq!(
        held.send_awaits,
        Some(RunAwaits::session_hold(
            1_900_000_004_321,
            Some(RunReason::AgentAsleep)
        ))
    );
    let mut bad = v["hold_wait"].clone();
    bad["send_awaits"]["party"] = json!("runner");
    assert!(serde_json::from_value::<SendReply>(bad).is_err());
    let mut bad = v["hold_wait"].clone();
    bad["state"] = json!("active");
    assert!(serde_json::from_value::<SendReply>(bad).is_err());
    let refusal: SendReply = round_trip(&v["start_refused"]);
    assert_eq!(refusal.reason.as_deref(), Some(REASON_START_REFUSED));
    assert_eq!(refusal.run_id.as_deref(), Some("run-5"));
}

#[test]
fn session_hold_companion_cause_and_fork_delay_stay_optional() {
    #[derive(serde::Deserialize)]
    struct OlderAwaitPerson {
        action: String,
    }

    let v = sample();
    let older_reader: OlderAwaitPerson = serde_json::from_value(v["key_refused"].clone()).unwrap();
    assert_eq!(older_reader.action, "sign_in");
    let key_refusal: AwaitPerson = round_trip(&v["key_refused"]);
    assert_eq!(key_refusal.cause, Some(AwaitCause::KeyRefused));
    let future: AwaitPerson = round_trip(&v["unknown_cause"]);
    assert_eq!(
        future.cause,
        Some(AwaitCause::Unknown("credentials_replaced".into()))
    );
    let older: AwaitPerson = round_trip(&json!({"action":"sign_in"}));
    assert_eq!(older.cause, None);

    let timed: ForkAccountHeldDetail = round_trip(&v["fork_account_held"]);
    assert_eq!(
        timed,
        ForkAccountHeldDetail::new()
            .with_routing_code("account_hold")
            .with_retry_after_s(60)
    );
    let older: ForkAccountHeldDetail = round_trip(&json!({"mismatch":"service_tier"}));
    assert_eq!((older.retry_after_s, older.retry_after_secs), (None, None));
}

#[test]
fn a_revision_that_nobody_could_undo_is_refused() {
    let check =
        |on: bool, rev: u64| check_request(json!({"on": on, "rev": rev}).as_object().unwrap());
    assert!(check(true, MAX_REV - 1).is_ok());
    assert!(check(false, MAX_REV).is_ok());
    assert_eq!(check(true, MAX_REV), Err("rev".into()));
    assert_eq!(check(false, MAX_REV + 1), Err("rev".into()));
}
