//! The optional `receiver_reads` on `prepare`: what the receiver can read (CONTRACT.md §7.4).

use cortexkit_role_agent_data::{
    describe::{DescribeReply, PREPARE_RECEIVER_READS},
    errors::{ErrorBody, RefusalCode},
    idempotency::{compare, Repeat},
    request::{CutRequest, Request},
    Op,
};
use serde_json::{json, Value};

fn sample() -> Value {
    serde_json::from_str(include_str!(
        "../test-vectors/agent-data-v1/prepare-receiver-reads.json"
    ))
    .unwrap()
}

fn decode(case: &Value) -> Result<Request, ErrorBody> {
    Request::decode(case["method"].as_str().unwrap(), &case["params"])
}

fn prepare(case: &Value) -> CutRequest {
    let Request::Prepare(request) = decode(case).unwrap() else {
        panic!("expected prepare");
    };
    request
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
        assert!(refusal.message.contains("receiver_reads"), "{refusal:?}");
    }
    let describe: DescribeReply = serde_json::from_value(sample["describe"].clone()).unwrap();
    assert_eq!(
        describe.features,
        Some(vec![PREPARE_RECEIVER_READS.to_owned()])
    );
    assert_eq!(serde_json::to_value(describe).unwrap(), sample["describe"]);
}

#[test]
fn only_prepare_takes_it() {
    let params = &sample()["requests"][0]["params"];
    for op in Op::ALL {
        if matches!(op, Op::Describe | Op::Busy | Op::Release) {
            continue;
        }
        let taken = Request::decode(op.method(), params).is_ok();
        assert_eq!(taken, op == Op::Prepare, "{op:?}");
    }
}

/// Anything but a declared format means the whole stream.
#[test]
fn unknown_and_unnamed_formats_are_not_readable() {
    let sample = sample();
    let newer = "broca/record-fields-v8+floor";
    let declared = prepare(&sample["requests"][0]);
    assert!(declared.receiver_can_read(newer));
    assert!(!declared.receiver_can_read("stream-2"));
    assert!(!prepare(&sample["requests"][1]).receiver_can_read(newer));
    let unknown = CutRequest::new(declared.refs, declared.cut_id);
    assert!(!unknown.receiver_can_read(newer));
    assert!(unknown
        .with_receiver_reads(vec![newer.to_owned()])
        .receiver_can_read(newer));
}

/// The receiver may be updated between a request and its repeat.
#[test]
fn a_repeat_with_another_list_is_the_same_request() {
    let case = &sample()["requests"][0];
    let first = decode(case).unwrap();
    for reads in [Some(json!([])), Some(json!(["stream-3"])), None] {
        let mut repeat = case.clone();
        let params = repeat["params"].as_object_mut().unwrap();
        match reads {
            Some(reads) => params.insert("receiver_reads".into(), reads),
            None => params.remove("receiver_reads"),
        };
        assert_eq!(compare(&first, &decode(&repeat).unwrap()), Repeat::Replay);
    }
}
