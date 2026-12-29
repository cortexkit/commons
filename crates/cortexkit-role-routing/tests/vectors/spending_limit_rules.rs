use super::{load, round_trip};
use cortexkit_role_routing::{
    account::{self, AccountForAnswer, OtherKey},
    capabilities as caps,
    cost::Cost,
    describe::{self, DescribeProblem, RoleDescribe},
    errors::{
        AccountUnservableReason, NoOtherKeyDetail, NoRouteReason, PinUnavailableReason, Refusal,
        RefusalCode, SpendLimitReached,
    },
    panel::{self, PanelProblem, SelectPanelAnswer, SelectPanelEstimate},
    refusals::{retry_class, RetryClass},
    select::{self, AnswerProblem, SelectAnswer},
};
use serde_json::{json, Value};

fn field(error: Refusal, expected: &str) {
    assert_eq!(error.code, RefusalCode::InvalidRequest);
    assert_eq!(error.detail["field"], expected);
}

#[test]
fn spending_limit_rules_cost_parses_and_checks_its_echo() {
    let vectors = load("spending-limit-rules.json");
    let groups = [caps::COST_NOTHING_EXTRA, caps::SELECT_PANEL_ESTIMATE];
    field(
        select::parse_select_request(&vectors["select"]).unwrap_err(),
        "cost",
    );
    field(
        account::parse_account_for_request(&vectors["account_for"]).unwrap_err(),
        "cost",
    );
    field(
        panel::parse_select_panel_request(&vectors["panel"]).unwrap_err(),
        "cost",
    );
    field(
        panel::parse_select_panel_request_serving(
            &vectors["estimate"],
            &[caps::SELECT_PANEL_ESTIMATE],
        )
        .unwrap_err(),
        "cost",
    );

    let select = select::parse_select_request_serving(&vectors["select"], &groups).unwrap();
    let account =
        account::parse_account_for_request_serving(&vectors["account_for"], &groups).unwrap();
    let panel = panel::parse_select_panel_request_serving(&vectors["panel"], &groups).unwrap();
    let estimate =
        panel::parse_select_panel_request_serving(&vectors["estimate"], &groups).unwrap();
    for cost in [
        select.cost,
        account.cost,
        panel.cost,
        estimate.cost,
        panel.seat_request(&[]).cost,
    ] {
        assert_eq!(cost, Some(Cost::NothingExtra));
    }
    assert_eq!(estimate.estimate, Some(true));
    let raw = &vectors["selection"];
    let mut selection: SelectAnswer = round_trip("selection", raw, raw);
    select::check_answer(&select, &selection).unwrap();
    selection.cost = None;
    assert_eq!(
        select::check_answer(&select, &selection),
        Err(AnswerProblem::CostEcho)
    );
    selection.cost = Some("future".into());
    assert_eq!(
        select::check_answer(&select, &selection),
        Err(AnswerProblem::CostEcho)
    );
    let raw = &vectors["admitted"];
    let mut admitted: AccountForAnswer = round_trip("admission", raw, raw);
    assert!(admitted.matches_requested_cost(&account));
    admitted.cost = None;
    assert!(!admitted.matches_requested_cost(&account));
    let raw = &vectors["panel_answer"];
    let mut answer: SelectPanelAnswer = round_trip("empty panel", raw, raw);
    panel::check_panel_answer(&panel, &answer).unwrap();
    answer.cost = None;
    assert_eq!(
        panel::check_panel_answer(&panel, &answer),
        Err(PanelProblem::CostEcho)
    );
    let raw = &vectors["estimate_answer"];
    let mut answer: SelectPanelEstimate = round_trip("estimate", raw, raw);
    panel::check_panel_estimate_cost(&estimate, &answer).unwrap();
    answer.seats[0].answer.cost = None;
    assert_eq!(
        panel::check_panel_estimate_cost(&estimate, &answer),
        Err(PanelProblem::SeatAnswer {
            slot: 0,
            problem: AnswerProblem::CostEcho
        })
    );

    for bad in [json!(false), json!(1), json!("free"), json!({})] {
        let mut raw = vectors["select"].clone();
        raw["cost"] = bad.clone();
        field(
            select::parse_select_request_serving(&raw, &groups).unwrap_err(),
            "cost",
        );
        let mut raw = vectors["estimate"].clone();
        raw["cost"] = bad.clone();
        field(
            panel::parse_select_panel_request_serving(&raw, &groups).unwrap_err(),
            "cost",
        );
        let mut raw = vectors["account_for"].clone();
        raw["cost"] = bad;
        field(
            account::parse_account_for_request_serving(&raw, &groups).unwrap_err(),
            "cost",
        );
    }
    let mut raw = vectors["account_for"].clone();
    raw["decision_id"] = json!("example-decision");
    field(
        account::parse_account_for_request_serving(&raw, &groups).unwrap_err(),
        "cost",
    );
    raw["cost"] = Value::Null;
    assert_eq!(
        account::parse_account_for_request_serving(&raw, &groups)
            .unwrap()
            .cost,
        None
    );
}

#[test]
fn spending_limit_rules_other_key_parses_and_remains_part_of_the_question() {
    let vectors = load("spending-limit-rules.json");
    let raw = &vectors["other_key"];
    let groups = [caps::ACCOUNT_FOR_CARD, caps::ACCOUNT_FOR_OTHER_KEY];
    field(
        account::parse_account_for_request(raw).unwrap_err(),
        "other_key",
    );
    for group in groups {
        field(
            account::parse_account_for_request_serving(raw, &[group]).unwrap_err(),
            "other_key",
        );
    }
    // The media group reads the member, too; its router judges by the decision.
    account::parse_account_for_request_serving(raw, &[caps::MEDIA_OTHER_KEY]).unwrap();
    assert_eq!(
        describe::check_describe(
            &RoleDescribe::new(vec![], false).with_capability(caps::MEDIA_OTHER_KEY)
        ),
        Err(DescribeProblem::MissingCapabilityDependency {
            group: caps::MEDIA_OTHER_KEY,
            requires: caps::SELECT_MEDIA
        })
    );
    let describe = RoleDescribe::new(vec![], false).with_capability(caps::ACCOUNT_FOR_OTHER_KEY);
    assert_eq!(
        describe::check_describe(&describe),
        Err(DescribeProblem::MissingCapabilityDependency {
            group: caps::ACCOUNT_FOR_OTHER_KEY,
            requires: caps::ACCOUNT_FOR_CARD
        })
    );
    describe::check_describe(
        &describe
            .with_capability(caps::ACCOUNT_FOR_CARD)
            .with_capability(caps::COST_NOTHING_EXTRA),
    )
    .unwrap();
    let request = account::parse_account_for_request_serving(raw, &groups).unwrap();
    assert_eq!(serde_json::to_value(&request).unwrap(), *raw);
    assert_eq!(
        request.other_key,
        Some(OtherKey::new(
            "example-present-admission",
            vec!["example-key-a".into()]
        ))
    );
    let mut larger = request.clone();
    larger
        .other_key
        .as_mut()
        .unwrap()
        .limited_keys
        .push("example-key-b".into());
    assert!(!larger.same_body(&request));
    for invalid in [
        json!([]),
        json!([""]),
        json!(["a", "a"]),
        json!("a"),
        json!((0..65).map(|id| id.to_string()).collect::<Vec<_>>()),
    ] {
        let mut raw = raw.clone();
        raw["other_key"]["limited_keys"] = invalid;
        field(
            account::parse_account_for_request_serving(&raw, &groups).unwrap_err(),
            "other_key.limited_keys",
        );
    }
    let mut raw = raw.clone();
    raw["other_key"]["limited_keys"] = json!((0..64).map(|id| id.to_string()).collect::<Vec<_>>());
    assert!(account::parse_account_for_request_serving(&raw, &groups).is_ok());
    raw["other_key"]["admission_id"] = json!("");
    field(
        account::parse_account_for_request_serving(&raw, &groups).unwrap_err(),
        "other_key.admission_id",
    );
}

#[test]
fn spending_limit_rules_refusals_keep_their_typed_details() {
    let vectors = load("spending-limit-rules.json");
    let refusals = vectors["refusals"].as_object().unwrap();
    for (name, raw) in refusals {
        let refusal: Refusal = round_trip(name, raw, raw);
        match refusal.code {
            RefusalCode::NoOtherKey => {
                assert_eq!(
                    retry_class(refusal.code.as_str(), &raw["detail"]),
                    RetryClass::Transient
                );
                let detail: NoOtherKeyDetail = round_trip(name, &raw["detail"], &raw["detail"]);
                assert_eq!(detail.keys_exhausted, name == "known_exhaustion");
                assert_eq!(Refusal::no_other_key(&detail).detail, refusal.detail);
            }
            RefusalCode::SpendLimitReached => {
                let detail: SpendLimitReached = round_trip(name, &raw["detail"], &raw["detail"]);
                assert_eq!(detail.keys_exhausted, name == "admission_exhaustion");
            }
            RefusalCode::PinUnavailable => assert_eq!(
                serde_json::from_value::<PinUnavailableReason>(raw["detail"]["reason"].clone())
                    .unwrap(),
                PinUnavailableReason::CostsExtra
            ),
            RefusalCode::NoRoute => assert_eq!(
                serde_json::from_value::<NoRouteReason>(raw["detail"]["reason"].clone()).unwrap(),
                NoRouteReason::NoneWithoutExtraCost
            ),
            RefusalCode::AccountUnservable => assert_eq!(
                serde_json::from_value::<AccountUnservableReason>(raw["detail"]["reason"].clone())
                    .unwrap(),
                AccountUnservableReason::NoneWithoutExtraCost
            ),
            _ => {}
        }
    }
}
