//! The optional `others` on `prepare`: the rest of the cut (CONTRACT.md §7.4).

use cortexkit_role_agent_data::{
    describe::{DescribeReply, PREPARE_OTHERS},
    errors::{ErrorBody, RefusalCode},
    idempotency::{compare, Repeat},
    refs::{Ref, Refs},
    request::{CutRequest, Request},
    Op,
};
use serde_json::{json, Value};

fn sample() -> Value {
    serde_json::from_str(include_str!(
        "../test-vectors/agent-data-v1/prepare-others.json"
    ))
    .unwrap()
}

fn decode(case: &Value) -> Result<Request, ErrorBody> {
    Request::decode(case["method"].as_str().unwrap(), &case["params"])
}

#[test]
fn the_samples_round_trip_and_the_refused_ones_are_invalid() {
    let sample = sample();
    for case in sample["requests"].as_array().unwrap() {
        assert_eq!(decode(case).unwrap().params(), case["params"], "{case}");
    }
    for case in sample["refused"].as_array().unwrap() {
        let refusal = decode(case).expect_err(case["name"].as_str().unwrap());
        assert_eq!(refusal.code, RefusalCode::InvalidRequest, "{case}");
        assert!(refusal.message.contains("others"), "{}", refusal.message);
    }
    let describe: DescribeReply = serde_json::from_value(sample["describe"].clone()).unwrap();
    assert_eq!(describe.features, Some(vec![PREPARE_OTHERS.to_owned()]));
    assert_eq!(serde_json::to_value(describe).unwrap(), sample["describe"]);
    let refusal: ErrorBody = serde_json::from_value(sample["refusal"].clone()).unwrap();
    assert_eq!(refusal.code, RefusalCode::ParticipantFailed);
    assert_eq!(
        refusal.participant_failed_detail().unwrap().unwrap().reason,
        sample["refusal"]["detail"]["reason"]
            .as_str()
            .map(Into::into)
    );
}

#[test]
fn only_prepare_takes_others() {
    let mut params = sample()["requests"][0]["params"].clone();
    for op in Op::ALL {
        if matches!(op, Op::Describe | Op::Busy | Op::Release) {
            continue;
        }
        assert_eq!(
            Request::decode(op.method(), &params).is_ok(),
            op == Op::Prepare,
            "{op:?}"
        );
    }
    params.as_object_mut().unwrap().remove("others");
    let Request::Prepare(request) = Request::decode(Op::Prepare.method(), &params).unwrap() else {
        panic!("expected prepare");
    };
    assert_eq!(request.others, None);
    assert_eq!(serde_json::to_value(&request).unwrap(), params);
}

#[test]
fn a_cut_holds_its_own_refs_and_the_others_and_an_unknown_rest_is_missing() {
    let Request::Prepare(request) = decode(&sample()["requests"][0]).unwrap() else {
        panic!("expected prepare");
    };
    let part = Ref::new("thalamus-sealed-part", "part-b");
    assert!(request.cut_holds(&Ref::new("broca-session", "session-1")));
    assert!(request.cut_holds(&part));
    assert!(!request.cut_holds(&Ref::new("broca-sealed-part", "part-b")));
    let older = CutRequest::new(request.refs.clone(), request.cut_id.clone());
    assert!(older.cut_holds(&Ref::new("broca-session", "session-1")));
    assert!(!older.cut_holds(&part));
}

#[test]
fn a_repeat_compares_others_as_a_set() {
    let case = &sample()["requests"][0];
    let first = decode(case).unwrap();
    let mut reordered = case.clone();
    reordered["params"]["others"]
        .as_array_mut()
        .unwrap()
        .reverse();
    assert_eq!(
        compare(&first, &decode(&reordered).unwrap()),
        Repeat::Replay
    );
    for others in [
        json!([]),
        json!([{"ref_kind": "broca-sealed-part", "ref": "part-a"}]),
    ] {
        let mut other = case.clone();
        other["params"]["others"] = others;
        assert_ne!(compare(&first, &decode(&other).unwrap()), Repeat::Replay);
    }
    let mut absent = case.clone();
    absent["params"].as_object_mut().unwrap().remove("others");
    assert_ne!(compare(&first, &decode(&absent).unwrap()), Repeat::Replay);
}

#[test]
fn a_ref_cannot_be_in_both_lists() {
    let own = Refs::new(vec![Ref::new("broca-session", "session-1")]).unwrap();
    let Request::Prepare(request) = decode(&sample()["requests"][1]).unwrap() else {
        panic!("expected prepare");
    };
    assert!(CutRequest::new(own.clone(), request.cut_id)
        .with_others(own)
        .is_err());
}
