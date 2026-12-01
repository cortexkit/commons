use cortexkit_role_tool_provider::{
    call::ToolCallRequest,
    call_yield::{parse_yield_request, YieldAnswer},
    consumer_reads_call_yield_v1, consumer_reads_held_release_v1,
    late_results::{EntryKind, LateEntry},
    result::{validate, ToolResult},
    vectors,
    withdraw::{CompletedResult, WithdrawAnswer},
    CALL_YIELD_V1, HELD_RELEASE_V1,
};
use serde_json::Value;

fn samples() -> Value {
    serde_json::from_str(vectors::file("held-release.json").expect("vector is listed")).unwrap()
}

fn strings(value: &Value) -> Option<Vec<String>> {
    value.as_array().map(|items| {
        items
            .iter()
            .map(|item| item.as_str().unwrap().to_owned())
            .collect()
    })
}

#[test]
fn held_release_capability_sits_beside_call_yield() {
    let samples = samples();
    assert_eq!(HELD_RELEASE_V1, "held-release/v1");
    let provided = strings(&samples["opt_in"]["provided_capabilities"]).unwrap();
    assert!(provided.iter().any(|name| name == CALL_YIELD_V1));
    assert!(provided.iter().any(|name| name == HELD_RELEASE_V1));
    let consumer = strings(&samples["opt_in"]["consumer_capabilities"]).unwrap();
    assert!(consumer_reads_held_release_v1(Some(&consumer)));
}

#[test]
fn held_release_requires_all_four_bind_declarations() {
    let names = [
        "tool-result/v1",
        "held-reply/v1",
        "call-yield/v1",
        "held-release/v1",
    ];
    for mask in 0..16 {
        let capabilities: Vec<String> = names
            .iter()
            .enumerate()
            .filter(|(bit, _)| mask & (1 << bit) != 0)
            .map(|(_, name)| (*name).to_owned())
            .collect();
        assert_eq!(
            consumer_reads_held_release_v1(Some(&capabilities)),
            mask == 15,
            "{capabilities:?}"
        );
    }
    assert!(!consumer_reads_held_release_v1(None));
    for case in samples()["bind_gate"].as_array().unwrap() {
        let capabilities = strings(&case["consumer_capabilities"]);
        assert_eq!(
            consumer_reads_held_release_v1(capabilities.as_deref()),
            case["releases"].as_bool().unwrap(),
            "{case}"
        );
    }
    // The release gate is stricter than plain call yielding, never looser.
    let call_yield_only: Vec<String> = names[..3].iter().map(|name| (*name).to_owned()).collect();
    assert!(consumer_reads_call_yield_v1(Some(&call_yield_only)));
    assert!(!consumer_reads_held_release_v1(Some(&call_yield_only)));
}

#[test]
fn held_release_requests_and_answers_decode() {
    let samples = samples();
    for case in samples["requests"].as_array().unwrap() {
        let request: ToolCallRequest = serde_json::from_value(case["request"].clone()).unwrap();
        parse_yield_request(&request).unwrap();
        let expected: YieldAnswer =
            serde_json::from_value(serde_json::json!({"answer": case["answer_if_eligible"]}))
                .unwrap();
        let reason = request.arguments["reason"].as_str().unwrap();
        let wanted = match reason {
            "person_message" | "urgent_notice" => YieldAnswer::Accepted,
            "runner_restart" => YieldAnswer::UnknownCall,
            _ => YieldAnswer::NotYieldable { reason: None },
        };
        assert_eq!(expected, wanted, "{reason}");
    }
    for answer in samples["answers"].as_array().unwrap() {
        let decoded: YieldAnswer = serde_json::from_value(answer.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), *answer);
    }
}

#[test]
fn held_release_entry_is_a_plain_terminal_result() {
    let samples = samples();
    let entry: LateEntry = serde_json::from_value(samples["release_entry"].clone()).unwrap();
    assert_eq!(entry.kind(), EntryKind::Result);
    assert!(entry.held().unwrap().is_none());
    let body = entry.result.clone().unwrap();
    assert!(
        body.get("held").is_none(),
        "a release result carries no held member"
    );
    let result: ToolResult = serde_json::from_value(body.clone()).unwrap();
    assert!(result.held.is_none());
    validate(&result).unwrap();

    let withdraw = WithdrawAnswer::decode(&samples["withdraw_after_release"]).unwrap();
    assert_eq!(
        withdraw,
        WithdrawAnswer::Completed {
            result: CompletedResult::Retained(body)
        }
    );
}
