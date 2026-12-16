use cortexkit_role_agent_data::{
    describe::{DescribeReply, CARRIED_IMPORT},
    errors::{
        carried_stream_invalid_reason, CarriedStreamInvalidDetail, Detail, ErrorBody, RefusalCode,
    },
    idempotency::{compare, Repeat},
    refs::CutId,
    request::{Carried, CarriedKind, CarriedStream, CutRequest, Request},
    waiting_for::{WaitingForReply, WaitingForRequest},
    Op,
};
use serde_json::{json, Value};

const CUT: &str = "0123456789abcdef0123456789abcdef";
const STREAM: &str = "89abcdef0123456789abcdef01234567";
const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn params() -> Value {
    json!({
        "refs": [{"ref_kind": "sample.stream", "ref": "stream-1"}],
        "cutId": CUT,
        "carried": {
            "kind": "move", "agent_id": "agent-example",
            "streams": [{"sessionRef": STREAM, "floor": 16, "end": 64, "digest": DIGEST}]
        }
    })
}

#[test]
fn carried_and_source_cut_id_are_mutually_exclusive() {
    let mut both = params();
    both["sourceCutId"] = json!("fedcba9876543210fedcba9876543210");
    for op in [Op::Import, Op::Activate] {
        let refusal = Request::decode(op.method(), &both).expect_err("both members were accepted");
        assert_eq!(refusal.code, RefusalCode::InvalidRequest);
        assert!(refusal.message.contains("carried and sourceCutId"));
    }
    assert!(serde_json::from_value::<CutRequest>(both).is_err());
}

#[test]
fn carried_is_only_accepted_by_diverged_import_and_activate() {
    let params = params();
    let expected = Carried::new(
        CarriedKind::Move,
        "agent-example",
        vec![CarriedStream::new(STREAM, 16, 64, DIGEST).unwrap()],
    )
    .unwrap();
    for op in Op::ALL {
        let result = Request::decode(op.method(), &params);
        if matches!(op, Op::Diverged | Op::Import | Op::Activate) {
            let request = result.unwrap();
            assert_eq!(request.params(), params);
            let (Request::Diverged(request)
            | Request::Import(request)
            | Request::Activate(request)) = request
            else {
                panic!("expected a carried request on {op:?}");
            };
            assert_eq!(request.carried.as_ref(), Some(&expected));
        } else {
            let refusal = result.unwrap_err();
            assert_eq!(refusal.code, RefusalCode::InvalidRequest);
            assert!(refusal.message.contains("carried is not allowed"), "{op:?}");
        }
    }
}

#[test]
fn carried_rejects_unknown_members_kinds_and_duplicate_streams() {
    let valid = params();
    let stream = &valid["carried"]["streams"][0];
    let with_extra = |mut value: Value| {
        value["extra"] = json!(true);
        value
    };
    for carried in [
        json!(null),
        json!(["move", "agent-example", []]),
        json!({"kind": "future", "agent_id": "agent-example", "streams": []}),
        json!({"kind": "move", "streams": []}),
        json!({"agent_id": "agent-example", "streams": []}),
        json!({"kind": "move", "agent_id": "agent-example"}),
        with_extra(valid["carried"].clone()),
        json!({"kind": "move", "agent_id": "agent-example", "streams": [with_extra(stream.clone())]}),
        json!({"kind": "move", "agent_id": "agent-example", "streams": [[STREAM, 16, 64, DIGEST]]}),
        json!({"kind": "move", "agent_id": "agent-example", "streams": [stream, stream]}),
    ] {
        let mut request = valid.clone();
        request["carried"] = carried;
        let refusal = Request::decode(Op::Import.method(), &request).unwrap_err();
        assert_eq!(refusal.code, RefusalCode::InvalidRequest, "{request}");
    }
}

#[test]
fn carried_validates_offsets_and_digest_and_allows_empty_streams() {
    let mut request = params();
    for (field, invalid) in [
        ("floor", json!(65)),
        ("floor", json!(-1)),
        ("end", json!(9_007_199_254_740_992_u64)),
        ("end", json!(64.5)),
        ("digest", json!(DIGEST.to_uppercase())),
        ("digest", json!(&DIGEST[..63])),
        ("digest", json!(format!("{}g", &DIGEST[..63]))),
    ] {
        let mut invalid_request = request.clone();
        invalid_request["carried"]["streams"][0][field] = invalid;
        let refusal = Request::decode(Op::Import.method(), &invalid_request).unwrap_err();
        assert_eq!(
            refusal.code,
            RefusalCode::InvalidRequest,
            "{invalid_request}"
        );
    }
    request["carried"]["streams"][0]["floor"] = json!(9_007_199_254_740_991_u64);
    request["carried"]["streams"][0]["end"] = json!(9_007_199_254_740_991_u64);
    assert!(Request::decode(Op::Import.method(), &request).is_ok());
    request["carried"]["streams"] = json!([]);
    assert_eq!(
        Request::decode(Op::Activate.method(), &request)
            .unwrap()
            .params(),
        request
    );
}

#[test]
fn carried_changes_are_part_of_import_idempotency() {
    let mut params = params();
    let first = Request::decode(Op::Import.method(), &params).unwrap();
    let repeat = Request::decode(Op::Import.method(), &first.params()).unwrap();
    assert_eq!(compare(&first, &repeat), Repeat::Replay);

    params["carried"]["streams"][0]["floor"] = json!(0);
    let changed = Request::decode(Op::Import.method(), &params).unwrap();
    assert_eq!(compare(&first, &changed), Repeat::Reused);

    params.as_object_mut().unwrap().remove("carried");
    let omitted = Request::decode(Op::Import.method(), &params).unwrap();
    assert_eq!(compare(&first, &omitted), Repeat::Reused);
}

#[test]
fn carried_describe_features_are_unique_nonempty_ascii_names() {
    let legacy = DescribeReply::new(vec!["sample.stream".into()], vec![], false);
    let longest = format!("a{}", "_0".repeat(31) + "z");
    let features = vec![
        CARRIED_IMPORT.to_owned(),
        longest.clone(),
        "future_2".into(),
    ];
    let expected = legacy.clone().with_features(features.clone()).unwrap();
    let mut wire = serde_json::to_value(&legacy).unwrap();
    assert!(wire.get("features").is_none());
    assert_eq!(legacy.clone().with_features(vec![]).unwrap(), legacy);

    wire["features"] = json!(features);
    assert_eq!(
        serde_json::from_value::<DescribeReply>(wire.clone()).unwrap(),
        expected
    );
    assert_eq!(serde_json::to_value(expected).unwrap(), wire);
    for invalid in [
        json!(null),
        json!([]),
        json!("carried_import"),
        json!([null]),
        json!([""]),
        json!(["_future"]),
        json!(["futUre"]),
        json!(["futuré"]),
        json!(["future-1"]),
        json!([format!("{longest}a")]),
        json!([CARRIED_IMPORT, CARRIED_IMPORT]),
    ] {
        wire["features"] = invalid;
        assert!(
            serde_json::from_value::<DescribeReply>(wire.clone()).is_err(),
            "{wire}"
        );
    }
}

#[test]
fn carried_waiting_for_requires_a_cut_only_when_waiting() {
    let request = WaitingForRequest::new("agent-example");
    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        json!({"agent_id": "agent-example"})
    );
    assert!(serde_json::from_value::<WaitingForRequest>(
        json!({"agent_id": "agent-example", "module": "extra"})
    )
    .is_err());
    let waiting =
        WaitingForReply::new("agent-example", true, None, Some(CutId::new(CUT).unwrap())).unwrap();
    let wire = json!({"agent_id": "agent-example", "waiting": true, "cut_id": CUT});
    assert_eq!(serde_json::to_value(&waiting).unwrap(), wire);
    assert_eq!(
        serde_json::from_value::<WaitingForReply>(wire).unwrap(),
        waiting
    );

    let mut not_waiting = WaitingForReply::new("agent-example", false, None, None).unwrap();
    assert_eq!(
        serde_json::to_value(&not_waiting).unwrap(),
        json!({"agent_id": "agent-example", "waiting": false})
    );
    not_waiting.waiting = true;
    assert!(not_waiting.validate().is_err());
    for invalid in [
        json!({"agent_id": "agent-example", "waiting": true}),
        json!({"agent_id": "agent-example", "waiting": true, "cut_id": null}),
        json!({"agent_id": "agent-example", "waiting": true, "cut_id": "malformed"}),
        json!({"agent_id": "agent-example", "waiting": false, "extra": true}),
    ] {
        assert!(serde_json::from_value::<WaitingForReply>(invalid).is_err());
    }
}

#[test]
fn carried_stream_invalid_detail_is_required_with_an_open_reason() {
    use carried_stream_invalid_reason::*;

    for reason in [
        DIGEST_MISMATCH,
        DIGEST_UNINDEXED,
        BELOW_FLOOR,
        OFFSET_OUT_OF_RANGE,
        "future_reason",
    ] {
        let detail = Detail::CarriedStreamInvalid(CarriedStreamInvalidDetail::new(STREAM, reason));
        let refusal =
            ErrorBody::with_typed_detail(detail.clone(), "cannot read the carried stream");
        assert_eq!(refusal.code, RefusalCode::CarriedStreamInvalid);
        assert_eq!(
            refusal.detail,
            Some(json!({"sessionRef": STREAM, "reason": reason}))
        );
        assert_eq!(refusal.typed_detail().unwrap(), Some(detail));
    }

    let mut refusal = ErrorBody::new(RefusalCode::CarriedStreamInvalid, "cannot read the stream");
    assert!(refusal.typed_detail().is_err());
    for detail in [
        json!(null),
        json!([STREAM, BELOW_FLOOR]),
        json!({"sessionRef": STREAM}),
        json!({"reason": BELOW_FLOOR}),
        json!({"sessionRef": STREAM, "reason": 1}),
        json!({"sessionRef": STREAM, "reason": BELOW_FLOOR, "extra": 1}),
    ] {
        refusal.detail = Some(detail);
        assert!(refusal.typed_detail().is_err());
    }
}
