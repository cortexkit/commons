use cortexkit_role_llm_runner::{
    capabilities as groups,
    describe::{check_describe, DescribeProblem},
    head_selection::{effective_model_from, ModelChangeCosts, ModelChangeCostsRequest, PlanModel},
    live::LiveEvent,
    ops,
    plan_notes::PlanNotesRefreshRequest,
    read::HeadMeta,
    run::RunStatus,
    session_change::{RefreshReply, RefreshRequest, RelaunchRefreshRequest},
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../test-vectors/llm-runner-v1/mid-run-model.json"
    ))
    .unwrap()
}

fn round_trip<T: DeserializeOwned + Serialize>(wire: &Value) -> T {
    let decoded: T = T::deserialize(wire).unwrap();
    assert_eq!(json!(decoded), *wire);
    decoded
}

#[test]
fn mid_run_model_choice_samples() {
    let vectors = vectors();
    let choices = vectors["choices"].as_array().unwrap();
    for choice in choices {
        let name = choice["name"].as_str().unwrap();
        let request: RefreshRequest = round_trip(&choice["request"]);
        let relaunch: RelaunchRefreshRequest = round_trip(&choice["request"]);
        let notes: PlanNotesRefreshRequest = round_trip(&choice["request"]);
        assert_eq!(
            PlanNotesRefreshRequest::from(request.clone()),
            notes,
            "{name}"
        );
        assert_eq!(notes.check_model_choice(true), Ok(()), "{name}");
        assert_eq!(
            RelaunchRefreshRequest::from(request.clone()),
            relaunch,
            "{name}"
        );
        assert_eq!(request.check_model_choice(true), Ok(()), "{name}");
        assert_eq!(relaunch.check_model_choice(true), Ok(()), "{name}");
        let reply: RefreshReply = round_trip(&choice["reply"]);
        if let Some(first) = choice["repeat_of"].as_str() {
            let first = choices.iter().find(|item| item["name"] == first).unwrap();
            assert_eq!(choice["request"], first["request"]);
            assert_eq!(choice["reply"], first["reply"]);
            continue;
        }
        let model = PlanModel::deserialize(&request.plan["model"]).unwrap();
        let latest =
            serde_json::from_value::<Option<PlanModel>>(choice["latest_plan_model"].clone())
                .unwrap();
        let prev = serde_json::from_value::<Option<_>>(choice["previous"].clone())
            .unwrap()
            .unwrap_or_default();
        let from = effective_model_from(
            request.model_from,
            request.model_basis.as_deref(),
            choice["basis"].as_str(),
            Some(&model),
            latest.as_ref(),
            prev,
        );
        assert_eq!(reply.model_from, request.model_from.map(|_| from), "{name}");
        let expected = choice
            .get("effective")
            .unwrap_or(&choice["reply"]["model_from"]);
        assert_eq!(json!(from), *expected, "{name}");
    }
}

#[test]
fn mid_run_model_invalid_requests_name_the_field() {
    for case in vectors()["refused"].as_array().unwrap() {
        let body = &case["request"];
        let field = case["refusal"]["detail"]["field"].as_str().unwrap();
        let capability = case["session_capability"].as_bool().unwrap_or(true);
        let base = RefreshRequest::deserialize(body);
        let relaunch = RelaunchRefreshRequest::deserialize(body);
        let notes = PlanNotesRefreshRequest::deserialize(body);
        if case["decode_error"] == true {
            assert!(base.unwrap_err().to_string().contains(field));
            assert!(relaunch.unwrap_err().to_string().contains(field));
            assert!(notes.unwrap_err().to_string().contains(field));
        } else {
            assert_eq!(base.unwrap().check_model_choice(capability), Err(field));
            assert_eq!(relaunch.unwrap().check_model_choice(capability), Err(field));
            assert_eq!(notes.unwrap().check_model_choice(capability), Err(field));
        }
    }
    let mut request: RefreshRequest =
        serde_json::from_value(vectors()["choices"][0]["request"].clone()).unwrap();
    request.model_basis = Some("é".repeat(200));
    assert_eq!(request.check_model_choice(true), Ok(()));
    assert!(RefreshRequest::deserialize(&json!(request)).is_ok());
    request.model_basis = Some("é".repeat(201));
    assert_eq!(request.check_model_choice(true), Err("model_basis"));
    assert!(RefreshRequest::deserialize(&json!(request))
        .unwrap_err()
        .to_string()
        .contains("model_basis"));
}

#[test]
fn mid_run_model_read_snapshots_and_live_events() {
    let vectors = vectors();
    for state in ["waiting", "failed", "none"] {
        let head: HeadMeta = round_trip(&vectors["head"][state]);
        let status: RunStatus = round_trip(&vectors["status"][state]);
        assert_eq!(head.model_change, status.model_change);
        assert_eq!(head.model_change.is_none(), state == "none");
    }
    for wire in vectors["events"].as_array().unwrap() {
        let event: LiveEvent = round_trip(wire);
        assert_eq!(LiveEvent::decode_strict(wire).unwrap(), event);
        assert_eq!(event.type_name(), wire["type"].as_str().unwrap());
    }
    for wire in vectors["malformed_events"].as_array().unwrap() {
        assert!(LiveEvent::decode_strict(wire).is_err(), "{wire}");
        assert_eq!(
            LiveEvent::deserialize(wire).unwrap(),
            LiveEvent::DisplayReset
        );
    }
    let mut head = vectors["head"]["waiting"].clone();
    head["unknown_head_member"] = json!(true);
    head["model_change"]["running"]["unknown_model_member"] = json!(true);
    assert!(HeadMeta::deserialize(&head).unwrap().model_change.is_some());
    let mut reply = vectors["choices"][0]["reply"].clone();
    reply["model_from"] = json!("future_moment");
    assert!(RefreshReply::deserialize(&reply)
        .unwrap()
        .model_from
        .is_none());
}

#[test]
fn mid_run_model_costs_are_open_and_ask_is_consistent() {
    let vectors = vectors();
    let costs = &vectors["costs"];
    round_trip::<ModelChangeCostsRequest>(&costs["request"]);
    for wire in costs["malformed_requests"].as_array().unwrap() {
        assert!(ModelChangeCostsRequest::deserialize(wire).is_err());
    }
    for name in ["running", "free", "unknown_fact", "idle"] {
        let reply: ModelChangeCosts = round_trip(&costs[name]);
        assert!(reply.ask_consistent(), "{name}");
        let mut built = ModelChangeCosts::new(
            reply.current.clone(),
            reply.model.clone(),
            reply.next_step.clone(),
            reply.next_run.clone(),
        );
        if let (Some(run), Some(basis)) = (&reply.run_id, &reply.basis) {
            built = built.with_running_run(run, basis, name == "unknown_fact");
        }
        assert_eq!(built, reply, "{name}");
    }
    let mut running = costs["running"].clone();
    running["future_member"] = json!(true);
    running["next_step"]
        .as_array_mut()
        .unwrap()
        .push(json!({"code":"future_code","values":{"count":4}}));
    let mut running = ModelChangeCosts::deserialize(&running).unwrap();
    let list = &running.next_step;
    assert_eq!(list[2].tokens_at_most(), Some(402));
    assert_eq!(
        (list[3].tokens(), list[3].limit_tokens()),
        (Some(402), Some(350))
    );
    assert_eq!(
        (list[4].pictures(), list[4].documents()),
        (Some(3), Some(2))
    );
    assert_eq!(
        (list[5].effort_from(), list[5].effort_to()),
        (Some("xhigh"), Some("high"))
    );
    assert_eq!(list[6].causes().unwrap().first().code, "sign_in_required");
    assert_eq!(list[7].values["count"], 4);
    running.ask = false;
    assert!(!running.ask_consistent());
    let mut idle = ModelChangeCosts::deserialize(&costs["idle"]).unwrap();
    idle.ask = true;
    assert!(!idle.ask_consistent());
}

#[test]
fn mid_run_model_discovery_requires_both_groups_and_costs_op() {
    let mut describe = json!({
        "majors":[{"version":"llm-runner/v1","ops":["role.describe","session.baseline","session.send","session.head","session.refresh","session.refresh_policy","session.flush_prefix","session.model_change_costs"],"stability":"alpha"}],
        "capabilities":["plans","head_selection","session_change","mid_run_model"],
        "implementation_version":"example","session_capabilities_from":"baseline"
    });
    assert!(check_describe(&describe)
        .unwrap()
        .declares(groups::MID_RUN_MODEL));
    for (group, problem) in [
        (
            groups::HEAD_SELECTION,
            "mid_run_model_without_head_selection",
        ),
        (
            groups::SESSION_CHANGE,
            "mid_run_model_without_session_change",
        ),
        (groups::MID_RUN_MODEL, "mid_run_model_op_without_group"),
    ] {
        let mut broken = describe.clone();
        broken["capabilities"]
            .as_array_mut()
            .unwrap()
            .retain(|g| g != group);
        assert!(check_describe(&broken)
            .unwrap_err()
            .contains(&DescribeProblem::Undecodable(problem.into())));
    }
    describe["majors"][0]["ops"].as_array_mut().unwrap().pop();
    assert!(check_describe(&describe)
        .unwrap_err()
        .contains(&DescribeProblem::GroupIncomplete {
            capability: groups::MID_RUN_MODEL,
            op: ops::SESSION_MODEL_CHANGE_COSTS,
        }));
}
