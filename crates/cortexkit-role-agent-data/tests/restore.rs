use cortexkit_role_agent_data::{
    errors::RefusalCode,
    idempotency::{compare, key, Repeat},
    refs::CutId,
    request::{CutRequest, Request},
    Op,
};
use serde_json::{json, Value};

const LEGACY_PARAMS: &str = concat!(
    "{\"refs\":[{\"ref_kind\":\"sample.stream\",\"ref\":\"stream-1\"}],",
    "\"cutId\":\"0123456789abcdef0123456789abcdef\"}"
);
const ARCHIVE_PARAMS: &str = concat!(
    "{\"refs\":[{\"ref_kind\":\"sample.stream\",\"ref\":\"stream-1\"}],",
    "\"cutId\":\"0123456789abcdef0123456789abcdef\",",
    "\"sourceCutId\":\"fedcba9876543210fedcba9876543210\"}"
);

#[test]
fn restore_steps_round_trip_with_and_without_source_cut_id() {
    let legacy: CutRequest = serde_json::from_str(LEGACY_PARAMS).unwrap();
    assert!(legacy.source_cut_id.is_none());
    assert_eq!(serde_json::to_string(&legacy).unwrap(), LEGACY_PARAMS);
    let source_cut_id = CutId::new("fedcba9876543210fedcba9876543210").unwrap();
    let archive = legacy.with_source_cut_id(source_cut_id);
    assert_eq!(serde_json::to_string(&archive).unwrap(), ARCHIVE_PARAMS);

    let params: Value = serde_json::from_str(ARCHIVE_PARAMS).unwrap();
    for op in [Op::Import, Op::Activate, Op::Abort] {
        let request = Request::decode(op.method(), &params).unwrap();
        assert_eq!(request.op(), op);
        assert_eq!(request.params(), params);
        assert_eq!(key(&request), Some((&archive.cut_id, op)));
        let (Request::Import(decoded) | Request::Activate(decoded) | Request::Abort(decoded)) =
            request
        else {
            panic!("expected a restore step for {op:?}");
        };
        assert_eq!(decoded, archive);
    }
}

#[test]
fn restore_source_cut_id_is_validated_and_refused_on_export() {
    let mut params: Value = serde_json::from_str(ARCHIVE_PARAMS).unwrap();
    let refused = Request::decode(Op::Export.method(), &params).unwrap_err();
    assert_eq!(refused.code, RefusalCode::InvalidRequest);
    assert!(refused.message.contains("sourceCutId"));

    for invalid in [
        json!(null),
        json!(1),
        json!("FEDCBA9876543210FEDCBA9876543210"),
        json!("fedcba9876543210fedcba987654321"),
        json!("fedcba9876543210fedcba987654321g"),
    ] {
        params["sourceCutId"] = invalid;
        let refused = Request::decode(Op::Import.method(), &params).unwrap_err();
        assert_eq!(refused.code, RefusalCode::InvalidRequest);
        assert!(refused.message.contains("sourceCutId"));
    }
}

#[test]
fn restore_source_cut_id_is_part_of_the_idempotent_request() {
    let mut params: Value = serde_json::from_str(ARCHIVE_PARAMS).unwrap();
    let first = Request::decode(Op::Import.method(), &params).unwrap();
    let same = Request::decode(Op::Import.method(), &first.params()).unwrap();
    assert_eq!(compare(&first, &same), Repeat::Replay);

    params["sourceCutId"] = json!("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    let changed = Request::decode(Op::Import.method(), &params).unwrap();
    assert_eq!(compare(&first, &changed), Repeat::Reused);

    let legacy = Request::decode(
        Op::Import.method(),
        &serde_json::from_str(LEGACY_PARAMS).unwrap(),
    )
    .unwrap();
    assert_eq!(compare(&first, &legacy), Repeat::Reused);
}
