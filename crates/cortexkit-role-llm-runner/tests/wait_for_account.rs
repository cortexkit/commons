//! Round-trips and cross-checks of `wait-for-account.json` (CONTRACT §9.35)
//! through the crate's public wire types only.

use cortexkit_role_llm_runner::{
    awaits::{AwaitAction, AwaitParty, RunAwaits},
    cache::ErrorBody,
    capabilities,
    describe::{check_describe, RoleDescribe},
    errors, ops,
    read::HeadMeta,
    run::{states as run_states, RunError, RunReason, RunResult},
    send::{SendReply, SendRequest, SendState, REASON_START_REFUSED},
    send_status::SEND_ID_FIELD,
    wait_for_account::{WaitingSend, WAIT_FOR_ACCOUNT_FIELD},
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};

fn sample() -> Value {
    serde_json::from_str(include_str!(
        "../test-vectors/llm-runner-v1/wait-for-account.json"
    ))
    .unwrap()
}

fn round_trip<T: DeserializeOwned + Serialize + PartialEq + std::fmt::Debug>(
    what: &str,
    value: &Value,
) -> T {
    let decoded: T =
        serde_json::from_value(value.clone()).unwrap_or_else(|e| panic!("{what} decode: {e}"));
    assert_eq!(
        serde_json::to_value(&decoded).unwrap(),
        *value,
        "{what} re-encodes differently"
    );
    let again: T = serde_json::from_value(serde_json::to_value(&decoded).unwrap()).unwrap();
    assert_eq!(again, decoded, "{what} second decode differs");
    decoded
}

#[test]
fn wait_for_account_samples_round_trip_and_agree() {
    let v = sample();
    assert_eq!(capabilities::WAIT_FOR_ACCOUNT, "wait_for_account");
    assert_eq!(WAIT_FOR_ACCOUNT_FIELD, capabilities::WAIT_FOR_ACCOUNT);
    assert_eq!(
        capabilities::group_ops(capabilities::WAIT_FOR_ACCOUNT),
        Some(&[ops::SESSION_SEND, ops::SESSION_HEAD][..])
    );

    let describe: RoleDescribe = round_trip("describe", &v["describe"]);
    let checked = check_describe(&v["describe"]).expect("describe passes check_describe");
    assert_eq!(describe, checked);
    assert!(checked.declares(capabilities::WAIT_FOR_ACCOUNT));

    // A send with the member decodes strictly and re-encodes `true`, never `false`.
    let send: SendRequest = round_trip("send", &v["send"]);
    assert_eq!(send.wait_for_account, Some(true));
    assert!(send.wait_for_account());
    assert_eq!(send.check_wait_for_account(), Ok(()));
    assert_eq!(
        SendRequest::new(send.prompt_text(), &send.send_id)
            .with_delivery(cortexkit_role_llm_runner::send::Delivery::Queue)
            .with_wait_for_account(true),
        send
    );

    // Four pending replies, one per named reason, each carrying its RunAwaits.
    let pending = &v["pending"];
    for key in [
        "account_limit",
        "account_free",
        "concurrency_full",
        "auth_required",
    ] {
        assert!(pending.get(key).is_some(), "missing pending sample {key}");
        let reply: SendReply = round_trip(key, &pending[key]);
        assert_eq!(reply.send_state(), SendState::Pending, "{key}");
        assert!(reply.delivered.is_none(), "{key}");
        let awaits = reply.send_awaits.as_ref().expect("send_awaits present");
        assert!(awaits.well_formed(), "{key}");
    }
    let limit: SendReply = serde_json::from_value(pending["account_limit"].clone()).unwrap();
    let limit_wait = limit.send_awaits.unwrap();
    assert_eq!(limit_wait.party, AwaitParty::Runner);
    assert_eq!(limit_wait.reason, Some(RunReason::AccountLimit));
    assert!(limit_wait.next_ms.is_some());

    let free: SendReply = serde_json::from_value(pending["account_free"].clone()).unwrap();
    let free_wait = free.send_awaits.unwrap();
    assert_eq!(free_wait.reason, Some(RunReason::AccountFree));
    assert_eq!(free_wait.next_ms, None);

    let capacity: SendReply = serde_json::from_value(pending["concurrency_full"].clone()).unwrap();
    let capacity_wait = capacity.send_awaits.unwrap();
    assert_eq!(capacity_wait.party, AwaitParty::Runner);
    assert_eq!(capacity_wait.reason, Some(RunReason::ConcurrencyFull));

    let sign_in: SendReply = serde_json::from_value(pending["auth_required"].clone()).unwrap();
    let sign_wait: RunAwaits = sign_in.send_awaits.unwrap();
    assert_eq!(sign_wait.party, AwaitParty::Person);
    assert_eq!(sign_wait.reason, Some(RunReason::AuthRequired));
    let person = sign_wait.person.as_ref().expect("person action");
    assert_eq!(person.action, AwaitAction::SignIn);

    // The head's waiting_send names the send's send_id and carries the same awaits.
    let head: HeadMeta = round_trip("head", &v["head"]);
    assert!(head.incarnation_valid());
    assert!(head.snapshot_consistent());
    let waiting: WaitingSend = head.waiting_send.clone().expect("waiting_send present");
    assert_eq!(
        waiting,
        serde_json::from_value::<WaitingSend>(v["head"]["waiting_send"].clone()).unwrap()
    );
    assert_eq!(waiting.send_id, send.send_id);
    assert!(waiting.well_formed());
    assert_eq!(&waiting.awaits, &limit_wait);

    // Refusals: every field the section names, decoded and re-encoded through
    // the public error-body type, and the request side refused by strict decode.
    let expected_fields = [
        ("wait_for_account_false", WAIT_FOR_ACCOUNT_FIELD),
        ("wait_for_account_null", WAIT_FOR_ACCOUNT_FIELD),
        ("wait_for_account_value", WAIT_FOR_ACCOUNT_FIELD),
        ("send_id_missing", SEND_ID_FIELD),
    ];
    for (key, field) in expected_fields {
        let case = &v["refusals"][key];
        assert_eq!(case["refusal"]["detail"]["field"], json!(field), "{key}");
        assert!(case["request"]["send_id"].is_string() == (key != "send_id_missing"));
        assert!(
            serde_json::from_value::<SendRequest>(case["request"].clone()).is_err(),
            "{key}"
        );
        let refusal: ErrorBody = round_trip(key, &case["refusal"]);
        assert_eq!(refusal.code, errors::INVALID_PARAMS, "{key}");
        assert!(errors::CODES.contains(&refusal.code.as_str()));
        assert_eq!(
            errors::refused_field(&refusal.code, Some(&refusal.detail)),
            Some(field),
            "{key}"
        );
    }
    // The absent-member send with the same prompt is valid, showing only the
    // member or missing send_id caused those refusals.
    let absent_member: SendRequest =
        serde_json::from_value(json!({"prompt": "Pick up oat milk on the way home.", "send_id": "send-ok-1", "delivery": "queue"})).unwrap();
    assert!(!absent_member.wait_for_account());

    // End by start_refused: not_delivered reply and its error run agree on run_id.
    let refused: SendReply = round_trip("start_refused", &v["start_refused"]);
    assert_eq!(refused.send_state(), SendState::NotDelivered);
    assert_eq!(refused.reason.as_deref(), Some(REASON_START_REFUSED));
    assert!(refused.delivered.is_none());
    assert!(refused.send_awaits.is_none());

    let run: RunResult = round_trip("start_refused_run", &v["start_refused_run"]);
    assert_eq!(run.state, run_states::ERROR);
    assert!(run.final_message_consistent());
    assert!(run.awaits_consistent());
    assert_eq!(run.run_id, refused.run_id.unwrap());
    let error: RunError = round_trip("start_refused error", &v["start_refused_run"]["error"]);
    assert_eq!(error.provider_code, errors::MODEL_UNKNOWN);
    let detail: cortexkit_role_llm_runner::errors::ModelUnavailableDetail =
        serde_json::from_value(error.detail.unwrap()).unwrap();
    assert_eq!(detail.provider, "example-provider");
    assert_eq!(detail.model.as_deref(), Some("example-model"));
}

#[test]
fn wait_for_account_samples_have_no_reuse_refusal_or_invented_account_names() {
    let text = include_str!("../test-vectors/llm-runner-v1/wait-for-account.json");
    assert!(!text.contains("send_id_reuse"));
    let v = sample();
    assert_eq!(v["send"]["send_id"], json!("send-groceries-1"));
    let head: HeadMeta = serde_json::from_value(v["head"].clone()).unwrap();
    assert_eq!(
        head.waiting_send.unwrap().awaits.reason,
        Some(RunReason::AccountLimit)
    );
}
