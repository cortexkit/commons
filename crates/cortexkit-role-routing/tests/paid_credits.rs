#![cfg(feature = "test-vectors")]

use cortexkit_role_routing::{
    account::{parse_account_for_request, AccountForAnswer},
    account_continue::{ContinueAnswer, ContinueOffer},
    vectors::{ROUTE_ACCOUNT_CONTINUE_JSON, ROUTE_ACCOUNT_FOR_JSON},
};
use serde_json::{json, Value};

#[test]
fn paid_credits_admission_replay_keeps_mark_and_absence_keeps_old_bytes() {
    let vectors: Value = serde_json::from_str(ROUTE_ACCOUNT_FOR_JSON).unwrap();
    let wire = &vectors["paid_credits"];
    let before = r#"{"admission":{"id":"admission-1","state":"admitted"},"account":{"provider":"example-subscription","account_id":"account-2","credential_id":"credential-2","method":"oauth"},"pin":{"id":"pin-2","generation":1,"affinity_expires_at_ms":1767229200000,"admission_valid_until_ms":1767226200000,"lease_valid_until_ms":1767225900000,"mode":"admit"},"reason":{"code":"headroom","decision_id":"allocation-5","policy_version":"2026-01-01","quota_age_band":"unknown"}}"#;
    assert_eq!(
        wire["unmarked"],
        serde_json::from_str::<Value>(before).unwrap()
    );
    let unmarked: AccountForAnswer = serde_json::from_value(wire["unmarked"].clone()).unwrap();
    assert!(!unmarked.paid_credits);
    assert_eq!(serde_json::to_string(&unmarked).unwrap(), before);
    assert_eq!(
        serde_json::to_value(unmarked.with_paid_credits()).unwrap()["paid_credits"],
        true
    );

    let first = &wire["same_admission"][0];
    let replay = &wire["same_admission"][1];
    assert_eq!(
        parse_account_for_request(&first["params"]).unwrap(),
        parse_account_for_request(&replay["params"]).unwrap()
    );
    let first_answer: AccountForAnswer = serde_json::from_value(first["answer"].clone()).unwrap();
    let replay_answer: AccountForAnswer = serde_json::from_value(replay["answer"].clone()).unwrap();
    assert_eq!(first_answer, replay_answer);
    assert!(replay_answer.paid_credits);
    assert_eq!(
        serde_json::to_value(replay_answer).unwrap(),
        replay["answer"]
    );
}

#[test]
fn paid_credits_reads_true_and_refuses_what_is_no_boolean_on_admissions_and_offers() {
    let offers: Value = serde_json::from_str(ROUTE_ACCOUNT_CONTINUE_JSON).unwrap();
    let offer = &offers["answers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|sample| sample["name"] == "paid_credits_offer")
        .unwrap()["answer"];
    let expected = ContinueAnswer::Offer(
        ContinueOffer::new(
            "credential-2",
            "account-2",
            "decision-extra",
            1_900_000_060_000,
        )
        .with_paid_credits(),
    );
    assert_eq!(
        serde_json::from_value::<ContinueAnswer>(offer.clone()).unwrap(),
        expected
    );
    assert_eq!(serde_json::to_value(expected).unwrap(), *offer);
    let admission: Value = serde_json::from_str(ROUTE_ACCOUNT_FOR_JSON).unwrap();
    let mut admission = admission["paid_credits"]["unmarked"].clone();
    let mut offer = offer.clone();
    // Routers leave the member out instead. A reader takes `false` for the same,
    // because an answer that it refuses would stop the work.
    admission["paid_credits"] = json!(false);
    offer["paid_credits"] = json!(false);
    let read: AccountForAnswer = serde_json::from_value(admission.clone()).unwrap();
    assert!(!read.paid_credits);
    assert!(serde_json::to_value(read)
        .unwrap()
        .get("paid_credits")
        .is_none());
    assert!(matches!(
        serde_json::from_value::<ContinueAnswer>(offer.clone()).unwrap(),
        ContinueAnswer::Offer(offer) if !offer.paid_credits
    ));
    for bad in [Value::Null, json!("true"), json!(1), json!({}), json!([])] {
        admission["paid_credits"] = bad.clone();
        offer["paid_credits"] = bad;
        assert!(serde_json::from_value::<AccountForAnswer>(admission.clone()).is_err());
        assert!(serde_json::from_value::<ContinueAnswer>(offer.clone()).is_err());
    }
}
