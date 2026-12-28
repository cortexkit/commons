use super::*;
use crate::{
    capabilities,
    describe::check_describe,
    promote::{PromoteReason, PromoteReply},
    send::{SendRequest, REASON_SELECTION_CHANGED},
    service_tier::ServiceTier,
    vectors, REQUIRED_OPS,
};

fn sample() -> Value {
    vectors::load("selected-turn.json")
}

fn request() -> Request {
    serde_json::from_value(sample()["request"].clone()).unwrap()
}

#[test]
fn selected_turn_wire_keeps_legacy_paths_closed_and_round_trips() {
    let vectors = sample();
    let body = &vectors["request"];
    let decoded = decode(body.as_object().unwrap(), true).unwrap().unwrap();
    assert_eq!(decoded.model().service_tier, Some(ServiceTier::Standard));
    assert_eq!(decoded.replaces().send_id, "old-send-1");
    assert_eq!(serde_json::to_value(decoded).unwrap(), *body);
    assert!(serde_json::from_value::<SendRequest>(body.clone()).is_err());
    let unsupported = decode(body.as_object().unwrap(), false).unwrap_err();
    assert_eq!(unsupported.code(), errors::DELIVERY_UNSUPPORTED);
    assert_eq!(
        unsupported.detail(),
        Some(json!({"delivery":"selected_turn"}))
    );

    let ordered = json!({"prompt":"a","send_id":"s","delivery":["selected_turn"]});
    assert_eq!(decode(ordered.as_object().unwrap(), true), Ok(None));
    assert!(serde_json::from_value::<SendRequest>(ordered).is_err());
    let ordinary = json!({"prompt":"a","send_id":"s","delivery":["idle_start"]});
    assert_eq!(decode(ordinary.as_object().unwrap(), true), Ok(None));
    assert!(serde_json::from_value::<SendRequest>(ordinary).is_ok());

    let end: SendReply = vectors::round_trip("selection changed", &vectors["not_delivered"]);
    assert_eq!(end.reason.as_deref(), Some(REASON_SELECTION_CHANGED));
    let promoted: PromoteReply =
        vectors::round_trip("selected turn can't promote", &vectors["not_promoted"]);
    assert_eq!(
        promoted,
        PromoteReply::NotPromoted {
            reason: PromoteReason::SelectedTurn
        }
    );
    for (wire, refusal) in vectors["refusals"].as_array().unwrap().iter().zip([
        Refusal::SelectionChanged,
        Refusal::ReplacedSendUnproven {
            send_id: "old-send-1".into(),
        },
    ]) {
        assert_eq!(wire["code"], refusal.code());
        assert_eq!(wire.get("detail").cloned(), refusal.detail());
        assert!(errors::CODES.contains(&refusal.code()));
        assert!(!errors::is_retryable(refusal.code()));
    }
}

#[test]
fn selected_turn_bad_members_name_the_exact_field() {
    fn refuses(body: Value, field: &str) {
        let refusal = decode(body.as_object().unwrap(), true).unwrap_err();
        assert_eq!(refusal.code(), errors::INVALID_PARAMS);
        assert_eq!(refusal.detail().unwrap()["field"], field);
        assert!(serde_json::from_value::<Request>(body)
            .unwrap_err()
            .to_string()
            .contains(field));
    }
    let original = sample()["request"].clone();
    for field in ["send_id", "model", "replaces"] {
        let mut missing = original.clone();
        missing.as_object_mut().unwrap().remove(field);
        refuses(missing, field);
    }
    for (field, invalid) in [
        ("replaces", Value::Null),
        ("replaces", json!({})),
        ("replaces", json!({"send_id":7})),
        ("replaces", json!({"send_id":"s","other":true})),
        ("replaces", json!({"send_id":""})),
        ("send_id", json!(3)),
        ("model", json!({"model":"b"})),
        ("model", json!({"provider":"p","model":"b","variant":7})),
        ("model", json!({"provider":"p","model":"b","extra":7})),
        ("plan", Value::Null),
        ("template", json!({})),
        ("service_tier", json!("future-tier")),
    ] {
        let mut body = original.clone();
        body[field] = invalid;
        refuses(body, field);
    }
    let mut nested = original;
    nested["model"]["service_tier"] = json!("standard");
    refuses(nested, "model.service_tier");
}

#[test]
fn selected_turn_checks_each_part_of_the_current_choice() {
    let absent = PlanModel::new("p", "m");
    let standard = absent.clone().with_service_tier(ServiceTier::Standard);
    assert!(selection_matches(&absent, Some(&standard)));
    assert!(selection_matches(&standard, Some(&absent)));
    assert!(!selection_matches(&absent, None));
    for different in [
        PlanModel::new("other", "m"),
        PlanModel::new("p", "other"),
        absent.clone().with_variant("low"),
        absent.clone().with_service_tier(ServiceTier::Fast),
    ] {
        assert!(!selection_matches(&absent, Some(&different)));
        assert!(!selection_matches(&different, Some(&absent)));
    }
    let variant = absent.with_variant("low");
    assert!(selection_matches(&variant, Some(&variant)));
}

#[test]
fn selected_turn_checks_id_then_proof_then_selection() {
    let request = request();
    let record = RecordedSend::new("session", "sender", request.replaces().send_id.as_str());
    let terminal = SendReply::new(states::NOT_DELIVERED);
    let proof = UndeliveredProof::from_receipt(record, &terminal);
    assert_eq!(
        check(
            &request,
            "session",
            "sender",
            None,
            proof,
            Some(request.model())
        ),
        Ok(Decision::Accept)
    );
    assert_eq!(
        check(&request, "session", "sender", None, proof, None),
        Err(Refusal::SelectionChanged)
    );
    for (session, sender, proof) in [
        ("session", "sender", None),
        ("other session", "sender", proof),
        ("session", "other sender", proof),
    ] {
        assert_eq!(
            check(&request, session, sender, None, proof, None),
            Err(Refusal::ReplacedSendUnproven {
                send_id: "old-send-1".into()
            })
        );
    }
    let known = Some(KnownRequest::Selected {
        request: &request,
        sender: "sender",
    });
    let mut repeat = request.params().clone();
    repeat.remove("service_tier");
    repeat.insert("expires_at_ms".into(), json!(42));
    let repeat = Request::try_from(repeat).unwrap();
    assert_eq!(
        check(&repeat, "session", "sender", known, None, None),
        Ok(Decision::KnownSend)
    );
    let mut changed = request.params().clone();
    changed.insert("prompt".into(), json!("Another prompt"));
    let changed = Request::try_from(changed).unwrap();
    assert_eq!(
        check(&changed, "session", "sender", known, None, None),
        Err(Refusal::SendIdReuse {
            field: "prompt".into()
        })
    );
}

#[test]
fn selected_turn_requires_positive_undelivered_facts() {
    let record = RecordedSend::new("session", "sender", "send");
    for state in [states::PENDING, states::ACTIVE, states::FINISHED] {
        assert!(UndeliveredProof::from_receipt(record, &SendReply::new(state)).is_none());
    }
    for (queued, refusal, start, proved) in [
        (true, Some("failed"), StartEvidence::NeverStarted, true),
        (true, Some("failed"), StartEvidence::Started, false),
        (true, Some("failed"), StartEvidence::Unknown, false),
        (true, None, StartEvidence::NeverStarted, false),
        (false, Some("failed"), StartEvidence::NeverStarted, false),
    ] {
        assert_eq!(
            UndeliveredProof::from_queued_refusal(record, queued, refusal, start).is_some(),
            proved
        );
    }
    let mut own = request().params().clone();
    own["replaces"]["send_id"] = own["send_id"].clone();
    let own = Request::try_from(own).unwrap();
    let record = RecordedSend::new("session", "sender", own.send_id());
    let proof = UndeliveredProof::from_receipt(record, &SendReply::new(states::NOT_DELIVERED));
    assert!(matches!(
        check(&own, "session", "sender", None, proof, Some(own.model())),
        Err(Refusal::ReplacedSendUnproven { .. })
    ));
}

#[test]
fn selected_turn_describe_requires_queue_without_adding_an_operation() {
    let mut describe = json!({"majors":[{"version":"llm-runner/v1","ops":REQUIRED_OPS}],
        "implementation_version":"test","session_capabilities_from":"admission","capabilities":["selected_turn"]});
    assert!(format!("{:?}", check_describe(&describe).unwrap_err())
        .contains("selected_turn_without_queue"));
    describe["capabilities"] = json!(["queue", "selected_turn"]);
    describe["majors"][0]["ops"] = json!([REQUIRED_OPS, &[crate::ops::SESSION_SEND]].concat());
    assert!(check_describe(&describe)
        .unwrap()
        .declares(capabilities::SELECTED_TURN));
    assert_eq!(
        capabilities::group_ops(capabilities::SELECTED_TURN),
        Some([].as_slice())
    );
}
