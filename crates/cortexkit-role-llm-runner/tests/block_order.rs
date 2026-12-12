use cortexkit_role_llm_runner::{
    capabilities as groups,
    describe::{check_describe, DescribeProblem, Major, RoleDescribe},
    live::{
        block_kinds, BlockStarted, LiveEvent, LiveSubscribeRequest, TextDelta, ToolInputDelta,
        ToolStarted,
    },
    ops,
    read::{PartOrder, ReadMessage},
    subscribe::SubscribeFrom,
    PROVIDES, REQUIRED_OPS,
};
use serde_json::{json, Value};

#[test]
fn block_order_opt_in_is_omitted_when_false_and_dropped_by_base() {
    let default: LiveSubscribeRequest = serde_json::from_str("{}").unwrap();
    assert!(!default.block_order);
    assert_eq!(serde_json::to_value(default).unwrap(), json!({}));
    let request = LiveSubscribeRequest::new(SubscribeFrom::Start).with_block_order(true);
    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        json!({"from":"start","block_order":true})
    );
    assert_eq!(
        serde_json::to_value(request.base()).unwrap(),
        json!({"from":"start"})
    );
    assert_eq!(
        serde_json::to_value(request.with_block_order(false)).unwrap(),
        json!({"from":"start"})
    );
}

#[test]
fn block_order_announcement_identity_kind_and_call_fields() {
    let block = BlockStarted::new("m1", 0, block_kinds::TOOL_CALL)
        .with_live_id("live-1")
        .with_tool_call_id("c1")
        .with_name("echo");
    let event = LiveEvent::BlockStarted(block);
    let wire = json!({"type":"block_started","live_id":"live-1","order":0,"kind":"tool_call","tool_call_id":"c1","name":"echo"});
    assert_eq!(event.type_name(), "block_started");
    assert_eq!(serde_json::to_value(&event).unwrap(), wire);
    assert_eq!(LiveEvent::decode_strict(&wire).unwrap(), event);
    assert_eq!(serde_json::from_value::<LiveEvent>(wire).unwrap(), event);

    let future = json!({"type":"block_started","mid":"m1","order":1,"kind":"future"});
    let expected = LiveEvent::BlockStarted(BlockStarted::new("m1", 1, block_kinds::OTHER));
    assert_eq!(LiveEvent::decode_strict(&future).unwrap(), expected);
    assert_eq!(
        serde_json::from_value::<LiveEvent>(future).unwrap(),
        expected
    );
    for kind in ["text", "reasoning", "tool_call", "tool_result", "file"] {
        assert_eq!(block_kinds::normalize(kind), kind);
        assert!(block_kinds::is_drawn(kind));
    }
    assert!(!block_kinds::is_drawn("other"));
    assert!(!block_kinds::is_drawn("future"));
    for (wire, problem) in [
        (
            json!({"type":"block_started","live_id":"bad id","order":0,"kind":"text"}),
            "live_id",
        ),
        (
            json!({"type":"block_started","mid":"m1","live_id":"live-1","order":0,"kind":"text"}),
            "mutually exclusive",
        ),
        (
            json!({"type":"block_started","order":0,"kind":"text"}),
            "missing mid or live_id",
        ),
        (
            json!({"type":"block_started","mid":"m1","order":0,"kind":"file","name":"echo"}),
            "only tool_call",
        ),
        (
            json!({"type":"block_started","mid":"m1","order":-1,"kind":"text"}),
            "expected u32",
        ),
    ] {
        assert!(
            LiveEvent::decode_strict(&wire)
                .unwrap_err()
                .contains(problem),
            "{wire}"
        );
    }
}

#[test]
fn block_order_live_frames_round_trip_and_leave_existing_bytes_unchanged() {
    let text = TextDelta::new("provider-1", "hey", "m1", "p1");
    let input = ToolInputDelta::new("c1", "{}", "m1", "p2");
    let tool = ToolStarted::new("m1", "c1", "echo", &json!({}), None, None);
    for (old, ordered, bytes) in [
        (
            LiveEvent::TextDelta(text.clone()),
            LiveEvent::TextDelta(text.clone().with_order(0)),
            r#"{"type":"text_delta","message_id":"provider-1","delta":"hey","mid":"m1","part":"p1"}"#,
        ),
        (
            LiveEvent::ReasoningDelta(text.clone()),
            LiveEvent::ReasoningDelta(text.with_order(0)),
            r#"{"type":"reasoning_delta","message_id":"provider-1","delta":"hey","mid":"m1","part":"p1"}"#,
        ),
        (
            LiveEvent::ToolInputDelta(input.clone()),
            LiveEvent::ToolInputDelta(input.with_order(0)),
            r#"{"type":"tool_input_delta","tool_call_id":"c1","delta":"{}","mid":"m1","part":"p2"}"#,
        ),
        (
            LiveEvent::ToolStarted(tool.clone()),
            LiveEvent::ToolStarted(tool.with_order(0)),
            r#"{"type":"tool_started","mid":"m1","tool_call_id":"c1","name":"echo","arguments":"{}"}"#,
        ),
    ] {
        assert_eq!(serde_json::to_string(&old).unwrap(), bytes);
        assert_eq!(
            LiveEvent::decode_strict(&serde_json::from_str(bytes).unwrap()).unwrap(),
            old
        );
        let mut wire: Value = serde_json::from_str(bytes).unwrap();
        wire["order"] = json!(0);
        assert_eq!(serde_json::to_value(&ordered).unwrap(), wire);
        assert_eq!(LiveEvent::decode_strict(&wire).unwrap(), ordered);
    }
}

#[test]
fn block_order_read_facts_preserve_holes_and_require_complete_ordered_assistant_keys() {
    let base = json!({"ordinal":1,"mid":"m1","message":{},"role":"assistant"});
    let mut empty = base.clone();
    empty["part_orders"] = json!([]);
    let entry: ReadMessage = serde_json::from_value(empty).unwrap();
    assert!(entry.part_orders.is_empty());
    assert_eq!(serde_json::to_value(&entry).unwrap(), base);
    assert!(entry.check_part_orders("user", &["a", "b"]).is_ok());
    let mut null = base.clone();
    null["part_orders"] = Value::Null;
    assert!(serde_json::from_value::<ReadMessage>(null).is_err());

    let mut wire = base;
    wire["part_orders"] = json!([{"part":"a","order":0},{"part":"b","order":2}]);
    let ordered: ReadMessage = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(&ordered).unwrap(), wire);
    assert!(ordered.check_part_orders("assistant", &["a", "b"]).is_ok());
    assert!(ordered.check_part_orders("user", &["a", "b"]).is_err());
    let mut user = ordered.clone();
    user.role = Some("user".into());
    assert!(user.check_part_orders("assistant", &["a", "b"]).is_err());
    for invalid in [
        vec![PartOrder::new("a", 0)],
        vec![PartOrder::new("a", 0), PartOrder::new("c", 2)],
        vec![PartOrder::new("a", 0), PartOrder::new("a", 2)],
        vec![PartOrder::new("b", 0), PartOrder::new("a", 2)],
        vec![PartOrder::new("a", 2), PartOrder::new("b", 2)],
        vec![PartOrder::new("a", 2), PartOrder::new("b", 0)],
    ] {
        assert!(entry
            .clone()
            .with_part_orders(invalid)
            .check_part_orders("assistant", &["a", "b"])
            .is_err());
    }
}

#[test]
fn block_order_describe_requires_both_groups_and_ops() {
    let declaration = |enabled: &[&str], extra_ops: &[&str]| {
        let describe = RoleDescribe::new(
            vec![Major::new(
                PROVIDES,
                REQUIRED_OPS
                    .iter()
                    .chain(extra_ops)
                    .map(|name| (*name).into())
                    .collect(),
                "alpha",
            )],
            "0.10.24",
        )
        .with_capabilities(enabled.iter().map(|name| (*name).into()).collect())
        .with_session_capabilities_from("baseline");
        check_describe(&serde_json::to_value(describe).unwrap())
    };
    let ops = [ops::SESSION_SUBSCRIBE, ops::SESSION_READ];
    for (dependency, error) in [
        (
            groups::READ_DISPLAY_FACTS,
            "block_order_without_live_events",
        ),
        (
            groups::LIVE_EVENTS,
            "block_order_without_read_display_facts",
        ),
    ] {
        assert_eq!(
            declaration(&[groups::BLOCK_ORDER, dependency], &ops).unwrap_err(),
            vec![DescribeProblem::Undecodable(error.into())]
        );
    }
    let enabled = [
        groups::BLOCK_ORDER,
        groups::READ_DISPLAY_FACTS,
        groups::LIVE_EVENTS,
    ];
    assert!(declaration(&enabled, &ops).is_ok());
    for op in ops {
        assert!(declaration(&enabled, &[]).unwrap_err().contains(
            &DescribeProblem::GroupIncomplete {
                capability: groups::BLOCK_ORDER,
                op
            }
        ));
    }
}
