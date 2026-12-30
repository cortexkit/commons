use cortexkit_restore::answer::{codes, read_lines, Answer, AnswerResult, HereNow};
use cortexkit_restore::call::Call;
use cortexkit_restore::plan::{Plan, SCHEMA};
use cortexkit_restore::run::{
    HereReply, HereRequest, Phase, RestoreActiveReply, RestoreActiveRequest, RestoreRunReply,
    RestoreRunRequest, RunState, Step, METHOD_RESTORE_HERE, OP_RESTORE_ACTIVE, OP_RESTORE_RUN,
    STEP_REMOVE_LOST, STEP_SETTINGS,
};
use serde_json::{json, Value};

fn plan_value() -> Value {
    json!({
        "schema": SCHEMA,
        "this_computer": false,
        "lost": {"name": "Study", "machine_id": "m_lost", "account_device": "d".repeat(64)},
        "here": {"machine_id": "m_here"},
        "joined": false,
        "backup": {
            "account_id": "acct",
            "device": "dev_lost",
            "manifest_id": "man",
            "commit_hash": "c".repeat(64),
            "made_at_ms": 1798286400000_u64
        },
        "modules": [{
            "module": "example",
            "version": "0.2.0",
            "how": "command",
            "after": [],
            "replaces": "folder",
            "bytes": 100,
            "entries": ["example/store"],
            "comes_back": [{"what": "chats", "count": 2}],
            "lost_here": [{"what": "items", "ids": ["i1"], "names": ["One"]}]
        }],
        "secrets": {},
        "settings": {"plan_sha256": "d".repeat(64), "changes": 0, "left_out": []},
        "left_out": [],
        "space": [{"disk": "/", "needed_bytes": 1000, "free_bytes": 5000}]
    })
}

fn plan_digest(v: &Value) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(serde_jcs::to_vec(v).unwrap()))
}

fn run_reply_value(state: &str) -> Value {
    let plan = plan_value();
    let digest = plan_digest(&plan);
    let mut reply = json!({
        "op": OP_RESTORE_RUN,
        "run": "rr_5f0c",
        "state": state,
        "confirmed_at_ms": 1798290000000_u64,
        "plan_sha256": digest,
        "plan": plan,
        "step": {
            "module": "example",
            "phase": "check",
            "folder": "/private/folder/example",
            "undo": "/private/undo/example",
            "document_sha256": "e".repeat(64),
            "storage": {"data_dir": "/custom/data", "namespace": "ns-1", "flags": [1, true]}
        }
    });
    if state != "running" {
        let map = reply.as_object_mut().unwrap();
        map.remove("plan");
        map.remove("plan_sha256");
        map.remove("step");
    }
    reply
}

#[test]
fn restore_run_requests_and_answers_in_each_state() {
    let req = RestoreRunRequest::new("rr_5f0c");
    assert_eq!(req.op, OP_RESTORE_RUN);
    assert_eq!(
        serde_json::to_string(&req).unwrap(),
        "{\"op\":\"restore.run\",\"run\":\"rr_5f0c\"}"
    );

    for (state_str, state_enum) in [
        ("running", RunState::Running),
        ("finished", RunState::Finished),
        ("stopped", RunState::Stopped),
        ("expired", RunState::Expired),
    ] {
        let bytes = serde_json::to_vec(&run_reply_value(state_str)).unwrap();
        let reply = RestoreRunReply::decode(&bytes).unwrap_or_else(|e| panic!("{state_str}: {e}"));
        assert_eq!(reply.state, state_enum);
        assert_eq!(reply.state.as_str(), state_str);
        assert_eq!(reply.is_running(), state_enum == RunState::Running);
        assert_eq!(reply.state.allows_action(), state_str == "running");

        if state_enum == RunState::Running {
            let (plan, step) = reply.verify_running("rr_5f0c").unwrap();
            assert_eq!(plan.modules.len(), 1);
            let step = step.unwrap();
            assert_eq!(step.module, "example");
            assert_eq!(step.phase, Phase::Check);
            assert_eq!(
                step.folder.as_deref(),
                Some(std::path::Path::new("/private/folder/example"))
            );
            assert_eq!(
                step.undo.as_deref(),
                Some(std::path::Path::new("/private/undo/example"))
            );
            assert!(step.has_folders());
            // storage stays an opaque JSON value, untouched.
            assert_eq!(
                step.storage.as_ref().unwrap()["data_dir"],
                json!("/custom/data")
            );
            assert_eq!(step.storage.as_ref().unwrap()["flags"], json!([1, true]));

            // Same module step works; another module's step refuses.
            reply.verify_step_for("rr_5f0c", "example").unwrap();
            let wrong_module = reply
                .verify_step_for("rr_5f0c", "different-module")
                .unwrap_err();
            assert_eq!(wrong_module.kind(), "other_modules_step");
            assert_eq!(wrong_module.code(), codes::RUN_UNKNOWN);
        } else {
            let err = reply.verify_running("rr_5f0c").unwrap_err();
            assert_eq!(err.kind(), "not_running");
            assert_eq!(err.code(), codes::RUN_UNKNOWN);
        }
    }
}

#[test]
fn running_reply_without_step_between_steps_is_valid_and_phases_include_here() {
    let mut v = run_reply_value("running");
    v["step"] = Value::Null;
    // Absent step also works (absent between two steps).
    let mut absent = v.clone();
    absent.as_object_mut().unwrap().remove("step");
    for sample in [v, absent] {
        let bytes = serde_json::to_vec(&sample).unwrap();
        let reply = RestoreRunReply::decode(&bytes).unwrap();
        let (_plan, step) = reply.verify_running("rr_5f0c").unwrap();
        assert!(
            step.is_none(),
            "between steps: step absent, running still true"
        );
    }

    for phase in ["here", "prepare", "check", "place", "start", "undo"] {
        let mut v = run_reply_value("running");
        v["step"]["phase"] = json!(phase);
        let reply = RestoreRunReply::from_value(v).unwrap();
        assert_eq!(reply.step.unwrap().phase.as_str(), phase);
    }

    // Non-data steps remove_lost and settings: have module and phase "place" without folders.
    for module in [STEP_REMOVE_LOST, STEP_SETTINGS] {
        let mut v = run_reply_value("running");
        v["step"] = json!({"module": module, "phase": "place", "storage": null});
        let reply = RestoreRunReply::from_value(v).unwrap();
        let step = reply.step.unwrap();
        assert_eq!(step.module, module);
        assert_eq!(step.phase, Phase::Place);
        assert!(!step.has_folders());
        assert_eq!(step.folder, None);
        assert_eq!(step.undo, None);
        assert_eq!(step.document_sha256, None);
        assert_eq!(step.storage, None);
        // Opaque storage can also be an array or string.
        let mut with_array = json!({"module": "example", "phase": "here"});
        with_array["storage"] = json!(["opaque", 1]);
        let step: Step = serde_json::from_value(with_array).unwrap();
        assert_eq!(step.storage, Some(json!(["opaque", 1])));
    }
}

#[test]
fn only_running_allows_anything_with_no_way_around_a_no() {
    // Unknown run (different run id from the one module was asked about).
    let reply = RestoreRunReply::from_value(run_reply_value("running")).unwrap();
    let err = reply.verify_running("rr_different").unwrap_err();
    assert_eq!(err.kind(), "run_mismatch");
    assert_eq!(err.code(), codes::RUN_UNKNOWN);

    // Missing plan or plan_sha256 on running reply.
    let mut no_plan = run_reply_value("running");
    no_plan.as_object_mut().unwrap().remove("plan");
    let err = RestoreRunReply::from_value(no_plan)
        .unwrap()
        .verify_running("rr_5f0c")
        .unwrap_err();
    assert_eq!(err.kind(), "missing_plan");
    assert_eq!(err.code(), codes::RUN_UNKNOWN);

    let mut no_digest = run_reply_value("running");
    no_digest.as_object_mut().unwrap().remove("plan_sha256");
    let err = RestoreRunReply::from_value(no_digest)
        .unwrap()
        .verify_running("rr_5f0c")
        .unwrap_err();
    assert_eq!(err.kind(), "missing_plan_digest");
    assert_eq!(err.code(), codes::RUN_UNKNOWN);

    // Tampered plan vs plan_sha256: even one changed field changes digest.
    let mut tampered = run_reply_value("running");
    tampered["plan"]["modules"][0]["module"] = json!("another");
    let err = RestoreRunReply::from_value(tampered)
        .unwrap()
        .verify_running("rr_5f0c")
        .unwrap_err();
    assert_eq!(err.kind(), "plan_digest_mismatch");
    assert_eq!(err.code(), codes::RUN_UNKNOWN);

    // Unknown member added to plan after service hashed it also breaks digest.
    let mut extra_member = run_reply_value("running");
    extra_member["plan"]["unexpected"] = json!(true);
    let err = RestoreRunReply::from_value(extra_member)
        .unwrap()
        .verify_running("rr_5f0c")
        .unwrap_err();
    assert_eq!(err.kind(), "plan_digest_mismatch");

    // Malformed plan_sha256 and document_sha256 shapes refused.
    let mut bad_sha = run_reply_value("running");
    bad_sha["plan_sha256"] = json!("xyz");
    assert!(matches!(
        RestoreRunReply::from_value(bad_sha),
        Err(cortexkit_restore::run::RunError::InvalidPlanDigest)
    ));

    // Service error bodies (unknown_op, not_in_plan or HTML/proxy failure) do not decode
    // as a restore.run answer -> module refuses run_unknown.
    for body in [
        br#"{"error":"unknown_op"}"#.as_slice(),
        br#"{"code":"not_in_plan","message":"no"}"#.as_slice(),
        br#"{"op":"restore.run","run":"rr_5f0c","error":"not_in_plan"}"#.as_slice(),
        b"Bad Gateway".as_slice(),
    ] {
        let err = RestoreRunReply::decode(body).unwrap_err();
        assert_eq!(
            err.code(),
            codes::RUN_UNKNOWN,
            "body {:?}",
            String::from_utf8_lossy(body)
        );
        let refusal = Answer::refused(err.code(), "This restore run is not known to be running.");
        assert_eq!(refusal.result, AnswerResult::Refused);
        assert_eq!(refusal.code, "run_unknown");
        assert_eq!(refusal.exit_code(), 1);
        let mut line = serde_json::to_vec(&refusal).unwrap();
        line.push(b'\n');
        let call = Call::parse(["/b", "--check", "--json", "--run", "rr_5f0c"]).unwrap();
        assert_eq!(
            read_lines(&line[..], &call, 1).unwrap().answer.code,
            "run_unknown"
        );
    }

    // Wrong op string also refused.
    let mut wrong_op = run_reply_value("running");
    wrong_op["op"] = json!("restore.other");
    assert!(RestoreRunReply::from_value(wrong_op).is_err());
}

#[test]
fn non_data_steps_refuse_other_phases_or_folders() {
    for module in [STEP_REMOVE_LOST, STEP_SETTINGS] {
        for step in [
            json!({"module": module, "phase": "check"}),
            json!({"module": module, "phase": "place", "folder": "/handoff"}),
            json!({"module": module, "phase": "place", "undo": "/undo"}),
        ] {
            let mut reply = run_reply_value("running");
            reply["step"] = step;
            let err = RestoreRunReply::from_value(reply).unwrap_err();
            assert_eq!(err.kind(), "invalid_non_data_step");
            assert_eq!(err.code(), codes::RUN_UNKNOWN);
        }
    }
}

#[test]
fn plan_in_reply_canonical_digest_verified_from_received_plan_bytes() {
    // plan serialized compactly vs pretty-printed with reordered keys in reply:
    // RFC 8785 canonical digest stays the same and verify_running accepts it.
    let mut reply = run_reply_value("running");
    reply["plan"]["secrets"] = json!({});
    reply["plan"]["settings"] = Value::Null;
    reply["plan"]["unexpected"] = json!({"preserved": true});
    reply["plan_sha256"] = json!(plan_digest(&reply["plan"]));
    let decoded: RestoreRunReply =
        serde_json::from_slice(&serde_json::to_vec(&reply).unwrap()).unwrap();
    decoded.verify_running("rr_5f0c").unwrap();

    let plan: Plan = decoded.plan.clone().unwrap();
    assert_eq!(
        plan.canonical_digest().unwrap(),
        reply["plan_sha256"].as_str().unwrap()
    );
    let forwarded = serde_json::to_value(&decoded).unwrap();
    assert_eq!(forwarded["plan"], reply["plan"]);
    RestoreRunReply::from_value(forwarded)
        .unwrap()
        .verify_running("rr_5f0c")
        .unwrap();
}

#[test]
fn restore_active_request_and_reply_shapes() {
    assert_eq!(OP_RESTORE_ACTIVE, "restore.active");
    let req = RestoreActiveRequest::new();
    assert_eq!(
        serde_json::to_string(&req).unwrap(),
        "{\"op\":\"restore.active\"}"
    );
    let default_req = RestoreActiveRequest::default();
    assert_eq!(default_req, req);

    let busy = RestoreActiveReply::new(Some("rr_active".to_owned()));
    assert_eq!(busy.active_run(), Some("rr_active"));
    let text = serde_json::to_string(&busy).unwrap();
    assert_eq!(text, "{\"op\":\"restore.active\",\"run\":\"rr_active\"}");
    let decoded: RestoreActiveReply = serde_json::from_str(&text).unwrap();
    assert_eq!(decoded.active_run(), Some("rr_active"));

    // No run under way: `run` member absent, never null in output.
    let idle = RestoreActiveReply::new(None);
    assert_eq!(idle.active_run(), None);
    assert_eq!(
        serde_json::to_string(&idle).unwrap(),
        "{\"op\":\"restore.active\"}"
    );
    let from_service: RestoreActiveReply =
        serde_json::from_str("{\"op\":\"restore.active\"}").unwrap();
    assert_eq!(from_service.active_run(), None);
}

#[test]
fn restore_here_query_and_reply_with_rows_or_refusal() {
    assert_eq!(METHOD_RESTORE_HERE, "restore.here");
    assert_eq!(HereRequest::METHOD, "restore.here");
    let req = HereRequest {};
    assert_eq!(serde_json::to_string(&req).unwrap(), "{}");

    // Rows reply: here_now with ids and names, or a store that could not be read.
    let rows = vec![
        HereNow::named(
            "items",
            Some(1),
            vec!["i1".into()],
            Some(vec!["One".into()]),
        )
        .unwrap(),
        HereNow::unreadable_store(),
    ];
    let reply = HereReply::rows(rows.clone());
    let bytes = serde_json::to_vec(&reply).unwrap();
    let decoded = HereReply::read(&bytes).unwrap();
    assert!(!decoded.is_refused());
    assert_eq!(decoded.here_now, rows);
    assert_eq!(decoded.refused, None);

    // Refusal reply: {"here_now": [], "refused": {"code": ..., "values": {...}}}.
    let mut values = serde_json::Map::new();
    values.insert("count".into(), json!(3));
    let values_map: std::collections::BTreeMap<String, Value> = values.into_iter().collect();
    for code in [
        codes::UNDELIVERED,
        codes::HERE_UNREADABLE,
        "module_own_reason",
    ] {
        let refusal = HereReply::refused(code, values_map.clone());
        assert!(refusal.is_refused());
        let value = serde_json::to_value(&refusal).unwrap();
        assert_eq!(value["here_now"], json!([]));
        assert_eq!(value["refused"]["code"], json!(code));
        assert_eq!(value["refused"]["values"], json!({"count": 3}));

        let wire = serde_json::to_vec(&refusal).unwrap();
        let decoded = HereReply::read(&wire).unwrap();
        assert!(decoded.is_refused());
        assert_eq!(decoded.refused.unwrap().code, code);
    }

    // Explicit refusal object with empty here_now also decodes as a refusal.
    let explicit =
        br#"{"here_now": [], "refused": {"code": "undelivered", "values": {"left": 2}}}"#;
    let parsed = HereReply::read(explicit).unwrap();
    assert_eq!(parsed.refused.unwrap().code, "undelivered".to_owned());

    // Invalid refusal codes or nonempty rows with refusal are refused on decode.
    assert!(HereReply::read(br#"{"here_now":[],"refused":{"code":"BAD","values":{}}}"#).is_err());
    assert!(HereReply::read(
        br#"{"here_now":[{"what":"x","ids":["1"]}],"refused":{"code":"undelivered","values":{}}}"#
    )
    .is_err());
}

#[test]
fn restore_here_reader_accepts_the_plain_object_form() {
    let plain = br#"{"here_now":[{"what":"items","count":1,"ids":["i1"],"names":["One"]}]}"#;
    let reply = HereReply::read(plain).unwrap();
    assert!(!reply.is_refused());
    assert_eq!(reply.here_now.len(), 1);
    assert_eq!(
        reply.here_now[0].ids.as_ref().unwrap(),
        &vec!["i1".to_owned()]
    );
    // Writer side stays the plain object, never wrapped in "result".
    let encoded = serde_json::to_value(&reply).unwrap();
    assert!(encoded.get("result").is_none());
    assert!(encoded.get("here_now").is_some());
}

#[test]
fn restore_here_refuses_malformed_deletion_rows_when_reading_and_writing() {
    let bad = HereNow {
        what: "items".into(),
        count: Some(2),
        ids: Some(vec!["item-1".into()]),
        ..HereNow::default()
    };
    assert!(serde_json::to_value(HereReply::rows(vec![bad])).is_err());
    for raw in [
        br#"{"here_now":[{"what":"items","count":2,"ids":["item-1"]}]}"#.as_slice(),
        br#"{"result":{"here_now":[{"what":"items","ids":["item-1"]}]}}"#,
        br#"{"refused":{"code":"undelivered","values":{}}}"#,
        br#"{"here_now":[{"what":"items"}],"refused":{"code":"undelivered","values":{}}}"#,
    ] {
        assert!(HereReply::read(raw).is_err());
    }
    let reply = HereReply::read(
        br#"{"here_now":[{"what":"items","count":"unreadable"},{"what":"unreadable"}]}"#,
    )
    .unwrap();
    assert_eq!(reply.here_now, vec![HereNow::unreadable_store()]);
}

#[test]
fn restore_here_reader_accepts_the_result_wrapper_form() {
    let wrapped_rows = br#"{"result":{"here_now":[{"what":"items","count":2,"ids":["i1","i2"],"names":["One","Two"]}]}}"#;
    let reply = HereReply::read(wrapped_rows).unwrap();
    assert_eq!(reply.here_now.len(), 1);
    assert_eq!(reply.here_now[0].count, Some(2));
    assert!(!reply.is_refused());

    // Refusal inside result wrapper also reads.
    let wrapped_refusal =
        br#"{"result":{"here_now":[],"refused":{"code":"here_unreadable","values":{}}}}"#;
    let refused = HereReply::read(wrapped_refusal).unwrap();
    assert!(refused.is_refused());
    assert_eq!(refused.refused.unwrap().code, "here_unreadable");

    // serde Deserialize and read/from_value share the same reader behaviour.
    let via_serde: HereReply = serde_json::from_slice(wrapped_rows).unwrap();
    assert_eq!(via_serde.here_now.len(), 1);
    let via_value = HereReply::from_value(serde_json::json!({"result": {"here_now": []}})).unwrap();
    assert_eq!(via_value.here_now, Vec::new());
}

#[test]
fn restore_here_reader_still_reads_result_when_other_members_sit_beside_it() {
    let with_siblings = br#"{
        "result": {"here_now": [{"what": "items", "count": 1, "ids": ["i9"], "names": ["Nine"]}]},
        "request_id": "req_7",
        "extra_envelope": {"anything": true}
    }"#;
    let reply = HereReply::read(with_siblings).unwrap();
    assert_eq!(reply.here_now.len(), 1);
    assert_eq!(
        reply.here_now[0].ids.as_ref().unwrap(),
        &vec!["i9".to_owned()]
    );

    // A non-object result or an envelope with no here_now/refused at all is refused.
    assert!(HereReply::read(br#"{"result": "not an object", "here_now": []}"#).is_err());
    assert!(HereReply::read(br#"{"result": {"other": 1}, "here_now": []}"#).is_err());
    assert!(HereReply::read(br#"{"error": "unknown"}"#).is_err());
    assert!(HereReply::read(b"not json").is_err());
}

#[test]
fn a_half_placed_module_is_named_also_without_a_run() {
    let old = RestoreActiveReply::new(None);
    assert_eq!(old.half_placed().unwrap(), None);

    let whole = RestoreActiveReply::new(None).with_half_placed([].into());
    assert_eq!(
        serde_json::to_value(&whole).unwrap(),
        serde_json::json!({"op": "restore.active", "half_placed": []})
    );
    assert_eq!(whole.half_placed().unwrap(), Some([].into()));

    let stopped = r#"{"op":"restore.active","half_placed":["example","other"]}"#;
    let stopped: RestoreActiveReply = serde_json::from_str(stopped).unwrap();
    assert_eq!(stopped.active_run(), None);
    let named = ["example".to_owned(), "other".to_owned()].into();
    assert_eq!(stopped.half_placed().unwrap(), Some(named));

    let odd = r#"{"op":"restore.active","half_placed":"example"}"#;
    let odd: RestoreActiveReply = serde_json::from_str(odd).unwrap();
    assert!(odd.half_placed().is_err());
}
