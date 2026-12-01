use std::collections::BTreeMap;

use cortexkit_role_agent_data::describe::{DescribeReply, Formats, Store};
use serde_json::json;

const REQUIRED_REPLY: &str = concat!(
    "{\"ref_kinds\":[\"display.session\"],",
    "\"stores\":[{\"name\":\"cards\",\"sync_class\":\"agent\"}],",
    "\"external\":false}"
);

fn reply() -> DescribeReply {
    DescribeReply::new(
        vec!["display.session".into()],
        vec![Store::new("cards", "agent")],
        false,
    )
}

#[test]
fn describe_absent_optional_round_trips_with_original_bytes() {
    let decoded: DescribeReply = serde_json::from_str(REQUIRED_REPLY).unwrap();
    assert!(!decoded.optional);
    assert!(decoded.formats.is_none());
    assert_eq!(decoded, reply());
    assert_eq!(serde_json::to_string(&decoded).unwrap(), REQUIRED_REPLY);
    assert_eq!(serde_json::to_string(&reply()).unwrap(), REQUIRED_REPLY);
}

#[test]
fn describe_formats_round_trip_in_ref_kind_order() {
    let wire = concat!(
        "{\"ref_kinds\":[\"sample.stream\",\"sample.session\"],\"stores\":[],\"external\":false,",
        "\"formats\":{\"writes\":{\"sample.stream\":\"stream=v3\",\"sample.session\":\"session/2.1\"},",
        "\"reads\":[\"stream=v3\",\"session/2.1\",\"session/2.0\"]}}"
    );
    let decoded: DescribeReply = serde_json::from_str(wire).unwrap();
    let expected = DescribeReply::new(
        vec!["sample.stream".into(), "sample.session".into()],
        vec![],
        false,
    )
    .with_formats(Formats::new(
        BTreeMap::from([
            ("sample.stream".into(), "stream=v3".into()),
            ("sample.session".into(), "session/2.1".into()),
        ]),
        vec![
            "stream=v3".into(),
            "session/2.1".into(),
            "session/2.0".into(),
        ],
    ));
    assert_eq!(decoded, expected);
    assert_eq!(
        serde_json::to_string(&decoded).unwrap(),
        concat!(
            "{\"ref_kinds\":[\"sample.stream\",\"sample.session\"],\"stores\":[],\"external\":false,",
            "\"formats\":{\"writes\":{\"sample.session\":\"session/2.1\",\"sample.stream\":\"stream=v3\"},",
            "\"reads\":[\"stream=v3\",\"session/2.1\",\"session/2.0\"]}}"
        )
    );
}

#[test]
fn describe_formats_is_a_strict_object_of_strings() {
    let mut wire: serde_json::Value = serde_json::from_str(REQUIRED_REPLY).unwrap();
    for invalid in [
        json!(null),
        json!([{}, []]),
        json!({"writes": {}}),
        json!({"writes": {"sample.session": 1}, "reads": []}),
        json!({"writes": {}, "reads": [null]}),
        json!({"writes": {}, "reads": [], "other": []}),
    ] {
        wire["formats"] = invalid;
        assert!(serde_json::from_value::<DescribeReply>(wire.clone()).is_err());
    }
}

#[test]
fn describe_optional_true_round_trips() {
    let wire = json!({
        "ref_kinds": ["display.session"],
        "stores": [{"name": "cards", "sync_class": "agent"}],
        "external": false,
        "optional": true
    });
    let decoded: DescribeReply = serde_json::from_value(wire.clone()).unwrap();
    assert!(decoded.optional);
    assert_eq!(decoded, reply().with_optional(true));
    assert_eq!(serde_json::to_value(&decoded).unwrap(), wire);
}

#[test]
fn describe_optional_false_is_required_and_not_serialized() {
    let mut wire: serde_json::Value = serde_json::from_str(REQUIRED_REPLY).unwrap();
    wire["optional"] = json!(false);
    let decoded: DescribeReply = serde_json::from_value(wire).unwrap();
    assert!(!decoded.optional);
    assert_eq!(serde_json::to_string(&decoded).unwrap(), REQUIRED_REPLY);
    assert_eq!(
        serde_json::to_string(&reply().with_optional(true).with_optional(false)).unwrap(),
        REQUIRED_REPLY
    );
}

#[test]
fn describe_optional_is_boolean_and_reply_remains_strict() {
    for invalid in [json!(null), json!("true"), json!(1), json!({})] {
        let mut wire: serde_json::Value = serde_json::from_str(REQUIRED_REPLY).unwrap();
        wire["optional"] = invalid;
        assert!(serde_json::from_value::<DescribeReply>(wire).is_err());
    }
    let mut wire: serde_json::Value = serde_json::from_str(REQUIRED_REPLY).unwrap();
    wire["future"] = json!(true);
    assert!(serde_json::from_value::<DescribeReply>(wire)
        .unwrap_err()
        .to_string()
        .contains("unknown field `future`"));
}

#[test]
fn describe_archive_defaults_to_false_and_only_serializes_true() {
    let decoded: DescribeReply = serde_json::from_str(REQUIRED_REPLY).unwrap();
    assert!(!decoded.archive);
    assert_eq!(serde_json::to_string(&decoded).unwrap(), REQUIRED_REPLY);

    let mut wire: serde_json::Value = serde_json::from_str(REQUIRED_REPLY).unwrap();
    wire["archive"] = json!(false);
    let decoded: DescribeReply = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(decoded, reply().with_archive(true).with_archive(false));
    assert_eq!(serde_json::to_string(&decoded).unwrap(), REQUIRED_REPLY);

    wire["archive"] = json!(true);
    let decoded: DescribeReply = serde_json::from_value(wire.clone()).unwrap();
    assert!(decoded.archive);
    assert_eq!(decoded, reply().with_archive(true));
    assert_eq!(serde_json::to_value(&decoded).unwrap(), wire);

    for invalid in [json!(null), json!("true"), json!(1), json!({})] {
        wire["archive"] = invalid;
        assert!(serde_json::from_value::<DescribeReply>(wire.clone()).is_err());
    }
}
