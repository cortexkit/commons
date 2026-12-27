use cortexkit_role_llm_runner::{
    capabilities, ops, send::SendReply, wait_for_account::WaitingSend,
};
use serde_json::json;

#[test]
fn causes_group_extends_send_and_head() {
    assert_eq!(capabilities::CAUSES, "causes");
    assert_eq!(
        capabilities::group_ops("causes"),
        Some(&[ops::SESSION_SEND, ops::SESSION_HEAD][..])
    );
}

#[test]
fn causes_round_trip_on_a_waiting_send_and_its_head_copy() {
    let wait = json!({
        "party": "person", "reason": "agent_asleep", "since_ms": 19,
        "causes": [{"code": "chat_on_hold", "group": "wait", "module": "llm-runner"}]
    });
    let send = json!({"state": "pending", "send_awaits": wait});
    let reply: SendReply = serde_json::from_value(send.clone()).unwrap();
    assert_eq!(serde_json::to_value(reply).unwrap(), send);
    let head = json!({"send_id": "send-a", "since_ms": 19, "awaits": wait});
    let waiting_send: WaitingSend = serde_json::from_value(head.clone()).unwrap();
    assert_eq!(serde_json::to_value(waiting_send).unwrap(), head);

    let mut invalid = send.clone();
    invalid["send_awaits"]["next_ms"] = json!(20);
    assert!(serde_json::from_value::<SendReply>(invalid).is_err());
    let mut old = send;
    old["send_awaits"].as_object_mut().unwrap().remove("causes");
    let reply: SendReply = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(reply).unwrap(), old);
}
