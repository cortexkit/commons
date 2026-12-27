use cortexkit_restore::answer::{codes, read_lines, Answer, HereNow};
use cortexkit_restore::call::Call;
use cortexkit_restore::manifest::{How, Replaces};
use cortexkit_restore::plan::{
    left_out_code, LostComputer, LostHere, Plan, PlanError, PlanModule, MAX_PLAN_BYTES, SCHEMA,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn commit_hash() -> String {
    "a".repeat(64)
}

fn plan_json() -> Value {
    json!({
        "schema": SCHEMA,
        "this_computer": false,
        "lost": {"name": "Study", "machine_id": "machine_lost", "account_device": "d".repeat(64)},
        "here": {"machine_id": "machine_here"},
        "joined": false,
        "backup": {
            "account_id": "acct_1",
            "device": "dev_123",
            "manifest_id": "man_1",
            "commit_hash": commit_hash(),
            "made_at_ms": 1798286400000_u64
        },
        "modules": [
            {
                "module": "example",
                "version": "0.2.0",
                "how": "command",
                "after": ["example-other"],
                "replaces": "folder",
                "bytes": 5242880,
                "entries": ["example/store"],
                "comes_back": [{"what": "chats", "count": 2}],
                "lost_here": [{"what": "items", "ids": ["item_1"], "names": ["Juniper"]}]
            },
            {
                "module": "example-other",
                "version": "0.1.0",
                "how": "copy",
                "after": [],
                "replaces": "folder",
                "bytes": 1024,
                "entries": [],
                "comes_back": [],
                "lost_here": [
                    {"what": "chats", "ids": ["c1", "c2"], "names": ["Chat one", "Chat two"]},
                    {"what": "items", "ids": ["item_2"], "names": ["Maple"]}
                ]
            }
        ],
        "secrets": {"example": ["example-service."]},
        "settings": {
            "plan_sha256": "b".repeat(64),
            "changes": 14,
            "left_out": [{"module": "example", "key": "folder", "why": "path"}]
        },
        "left_out": [
            {"module": "not_here", "code": "not_installed"},
            {"module": "future", "code": "future_reason"}
        ],
        "space": [{"disk": "/", "needed_bytes": 10485760, "free_bytes": 209715200}]
    })
}

#[test]
fn plan_canonical_bytes_are_rfc8785_and_digest_matches_independent_sha256() {
    // Non-canonical input: unsorted keys, whitespace, CRLF spaces.
    let raw = r#"{
        "space": [{"free_bytes": 209715200, "disk": "/", "needed_bytes": 10485760}],
        "schema": "cortexkit.restore-plan/v1",
        "this_computer": false,
        "here": {"machine_id": "machine_here"},
        "joined": false,
        "backup": {"made_at_ms": 1798286400000, "commit_hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                   "device": "dev_123", "manifest_id": "man_1", "account_id": "acct_1"},
        "modules": []
    }"#;
    let plan = Plan::from_slice(raw.as_bytes()).unwrap();
    let bytes = plan.canonical_bytes().unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert_eq!(
        text,
        r#"{"backup":{"account_id":"acct_1","commit_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","device":"dev_123","made_at_ms":1798286400000,"manifest_id":"man_1"},"here":{"machine_id":"machine_here"},"joined":false,"modules":[],"schema":"cortexkit.restore-plan/v1","space":[{"disk":"/","free_bytes":209715200,"needed_bytes":10485760}],"this_computer":false}"#
    );
    let raw_value: Value = serde_json::from_str(raw).unwrap();
    assert_eq!(bytes, serde_jcs::to_vec(&raw_value).unwrap());
    let expected_digest = format!("{:x}", Sha256::digest(&bytes));
    assert_eq!(plan.canonical_digest().unwrap(), expected_digest);
}

#[test]
fn plan_preserves_unknown_members_in_canonical_digest_and_open_codes() {
    let mut with_extra = plan_json();
    with_extra["future_top"] = json!({"z": 1, "a": [true, null]});
    with_extra["modules"][0]["future_mod"] = json!("kept");
    with_extra["modules"][0]["lost_here"][0]["future_row"] = 7.into();

    let base_plan = Plan::from_value(plan_json()).unwrap();
    let extra_plan = Plan::from_value(with_extra.clone()).unwrap();
    assert_ne!(
        base_plan.canonical_digest().unwrap(),
        extra_plan.canonical_digest().unwrap(),
        "unknown members must contribute to canonical bytes and digest"
    );

    let canon = String::from_utf8(extra_plan.canonical_bytes().unwrap()).unwrap();
    assert!(canon.contains("\"future_top\":{\"a\":[true,null],\"z\":1}"));
    assert!(canon.contains("\"future_mod\":\"kept\""));
    assert!(canon.contains("\"future_row\":7"));

    // Independent digest check over serde_jcs of raw plan Value.
    let expected_bytes = serde_jcs::to_vec(&with_extra).unwrap();
    assert_eq!(extra_plan.canonical_bytes().unwrap(), expected_bytes);

    // left_out codes: known and unknown stay readable as strings.
    let left = &extra_plan.left_out;
    assert_eq!(left[0].code, "not_installed");
    assert_eq!(left[0].known_code(), Some(left_out_code::NOT_INSTALLED));
    assert_eq!(left[1].code, "future_reason");
    assert_eq!(left[1].known_code(), None);
    assert_eq!(left_out_code::KNOWN.len(), 6);

    // Round trip through Value keeps unknown left_out code and extra members.
    let recoded = Plan::from_slice(&extra_plan.canonical_bytes().unwrap()).unwrap();
    assert_eq!(recoded, extra_plan);
    assert_eq!(recoded.left_out[1].code, "future_reason");
}

#[test]
fn plan_checks_schema_size_commit_hash_and_closed_words() {
    let mut v = plan_json();
    v["schema"] = json!("other-schema/v1");
    assert!(matches!(
        Plan::from_value(v),
        Err(PlanError::WrongSchema { .. })
    ));

    let mut v = plan_json();
    v["backup"]["commit_hash"] = json!("ABC");
    assert_eq!(
        Plan::from_value(v).unwrap_err(),
        PlanError::InvalidCommitHash
    );
    let mut v = plan_json();
    v["backup"]["commit_hash"] = json!("A".repeat(64));
    assert_eq!(
        Plan::from_value(v).unwrap_err(),
        PlanError::InvalidCommitHash
    );

    // Unknown how and replaces and settings why are errors.
    let mut v = plan_json();
    v["modules"][0]["how"] = json!("teleport");
    assert!(matches!(
        Plan::from_value(v),
        Err(PlanError::Invalid { .. })
    ));
    let mut v = plan_json();
    v["modules"][0]["replaces"] = json!("other");
    assert!(matches!(
        Plan::from_value(v),
        Err(PlanError::Invalid { .. })
    ));
    for why in [
        "path",
        "program",
        "this_computer",
        "other_system",
        "service",
        "refused",
    ] {
        let mut v = plan_json();
        v["settings"]["left_out"][0]["why"] = json!(why);
        assert!(Plan::from_value(v).is_ok(), "{why}");
    }
    let mut v = plan_json();
    v["settings"]["left_out"][0]["why"] = json!("mystery");
    assert!(matches!(
        Plan::from_value(v),
        Err(PlanError::Invalid { .. })
    ));

    // At most 256 KiB in canonical bytes, tested on exact boundary.
    let mut base = plan_json();
    base["pad"] = json!("");
    let overhead = serde_jcs::to_vec(&base).unwrap().len();
    let pad_exact = MAX_PLAN_BYTES - overhead;
    base["pad"] = json!("x".repeat(pad_exact));
    assert_eq!(serde_jcs::to_vec(&base).unwrap().len(), MAX_PLAN_BYTES);
    let exact = Plan::from_value(base.clone()).unwrap();
    assert_eq!(exact.canonical_bytes().unwrap().len(), MAX_PLAN_BYTES);

    base["pad"] = json!("x".repeat(pad_exact + 1));
    assert!(matches!(
        Plan::from_value(base),
        Err(PlanError::TooLarge { .. })
    ));

    // Over-size constructed plan also fails canonical_bytes, never silently digests.
    let mut big = exact;
    big.extra
        .insert("pad".to_owned(), json!("x".repeat(pad_exact + 1)));
    assert!(matches!(
        big.canonical_bytes(),
        Err(PlanError::TooLarge { .. })
    ));
}

#[test]
fn plan_module_order_lookup_and_lost_and_empty_entries_rules() {
    let plan = Plan::from_value(plan_json()).unwrap();
    assert_eq!(plan.modules[0].module, "example");
    assert_eq!(plan.modules[1].module, "example-other");
    assert_eq!(plan.modules[0].how, How::Command);
    assert_eq!(plan.modules[1].how, How::Copy);
    assert_eq!(plan.modules[0].replaces, Replaces::Folder);

    assert_eq!(plan.module("example-other").unwrap().version, "0.1.0");
    assert!(plan.module("absent").is_none());
    assert!(plan.modules[1].entries.is_empty());

    // lost is allowed with this_computer: true; account_device controls removal.
    let mut v = plan_json();
    v["this_computer"] = json!(true);
    assert!(Plan::from_value(v.clone()).unwrap().removes_lost_computer());
    v["lost"]["account_device"] = Value::Null;
    let without_device = Plan::from_value(v.clone()).unwrap();
    assert!(!without_device.removes_lost_computer());
    assert_eq!(without_device.lost.as_ref().unwrap().name, "Study");

    // account_device, when present, is a 64 lowercase hex public key.
    for bad in ["dev_123", "D".repeat(64).as_str(), "abc"] {
        let mut bad_v = plan_json();
        bad_v["lost"]["account_device"] = json!(bad);
        assert_eq!(
            Plan::from_value(bad_v).unwrap_err(),
            cortexkit_restore::plan::PlanError::InvalidAccountDevice,
            "{bad}"
        );
    }
    let mut no_key = plan_json();
    no_key["lost"]
        .as_object_mut()
        .unwrap()
        .remove("account_device");
    assert!(!Plan::from_value(no_key).unwrap().removes_lost_computer());

    // settings and secrets optional on decode; serialize omits absent optionals.
    v.as_object_mut().unwrap().remove("settings");
    v.as_object_mut().unwrap().remove("secrets");
    let p = Plan::from_value(v).unwrap();
    assert!(p.settings.is_none());
    let encoded = serde_json::to_value(&p).unwrap();
    assert!(encoded.get("settings").is_none());
    assert_eq!(p.settings, None);
    assert!(p.canonical_bytes().is_ok());
}

#[test]
fn may_delete_accepts_ids_in_lost_here_of_any_module_with_matching_what() {
    let plan = Plan::from_value(plan_json()).unwrap();

    // item_2 is in lost_here of module "example-other" (not "example"): allowed
    // because check looks at lost_here of ALL modules under whichever module.
    let rows = vec![
        HereNow::named(
            "items",
            Some(1),
            vec!["item_2".into()],
            Some(vec!["Maple".into()]),
        )
        .unwrap(),
        HereNow::named("chats", Some(2), vec!["c1".into(), "c2".into()], None).unwrap(), // side without names doesn't refuse
        HereNow::counted("chats", 4), // row without ids is only a count: passed over
    ];
    assert_eq!(plan.may_delete("example", &rows), Ok(()));

    // Same id under a different `what` is NOT allowed.
    let wrong_what = vec![HereNow::named(
        "notes",
        Some(1),
        vec!["item_1".into()],
        Some(vec!["Juniper".into()]),
    )
    .unwrap()];
    let err = plan.may_delete("example", &wrong_what).unwrap_err();
    assert_eq!(err.new_ids(), &vec!["item_1".to_owned()]);
}

#[test]
fn a_store_that_cant_be_read_needs_a_yes_under_its_own_module() {
    let unreadable = HereNow::unreadable_store();
    let mut plan = Plan::from_value(plan_json()).unwrap();
    let refused = plan
        .may_delete("example", std::slice::from_ref(&unreadable))
        .unwrap_err();
    assert_eq!(refused.here_now(), std::slice::from_ref(&unreadable));

    let row = LostHere::try_from(unreadable.clone()).unwrap();
    assert_eq!(row, LostHere::unreadable_store());
    let module = plan.modules.iter_mut().find(|m| m.module == "example");
    module.unwrap().lost_here = vec![row];
    let bytes = plan.canonical_bytes().unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(
        text.contains(r#""lost_here":[{"what":"unreadable"}]"#),
        "{text}"
    );
    let read = Plan::from_value(serde_json::from_slice(&bytes).unwrap()).unwrap();
    assert_eq!(read, plan);
    assert_eq!(
        read.may_delete("example", std::slice::from_ref(&unreadable)),
        Ok(())
    );
    for other in ["example-other", "nobody"] {
        assert!(read
            .may_delete(other, std::slice::from_ref(&unreadable))
            .is_err());
    }
    // Once the store can be read, what it holds has to stand in the plan like anything else.
    let named = HereNow::from_all("fonsos", vec!["agent_new".into()], None).unwrap();
    assert!(read.may_delete("example", &[named]).is_err());
}

#[test]
fn a_row_that_names_nothing_is_no_row_of_a_plan() {
    let mut plan = Plan::from_value(plan_json()).unwrap();
    plan.modules[0].lost_here = vec![LostHere {
        what: "fonsos".into(),
        ..LostHere::default()
    }];
    assert!(plan.canonical_bytes().is_err());
    assert!(LostHere::try_from(HereNow::counted("fonsos", 3)).is_err());
}

#[test]
fn may_delete_refuses_a_new_id_with_plan_changed_and_the_new_ids() {
    let plan = Plan::from_value(plan_json()).unwrap();
    let rows = vec![
        HereNow::named(
            "items",
            Some(3),
            vec!["item_1".into(), "brand_new_1".into(), "brand_new_2".into()],
            Some(vec!["Juniper".into(), "New one".into(), "New two".into()]),
        )
        .unwrap(),
        HereNow::named("items", Some(1), vec!["brand_new_1".into()], None).unwrap(),
    ];
    let err = plan.may_delete("example", &rows).unwrap_err();
    assert_eq!(
        err.new_ids(),
        &vec!["brand_new_1".to_owned(), "brand_new_2".to_owned()]
    );
    assert!(err.other_names().is_empty());
    assert_eq!(err.code(), codes::PLAN_CHANGED);

    // plan_changed answer: refused / plan_changed, exit 1, validates and reads.
    let answer: Answer = err.refusal();
    assert_eq!(
        answer.result,
        cortexkit_restore::answer::AnswerResult::Refused
    );
    assert_eq!(answer.code, "plan_changed");
    assert_eq!(answer.exit_code(), 1);
    answer.validate().unwrap();
    let mut bytes = Vec::new();
    assert_eq!(answer.write_to(&mut bytes).unwrap(), 1);
    let call = Call::parse(["/b", "--json"]).unwrap();
    let read = read_lines(&bytes[..], &call, 1).unwrap();
    assert_eq!(read.answer.code, "plan_changed");

    // Custom sentence path also works.
    let custom = err.answer("What is here changed.");
    assert_eq!(custom.sentence, "What is here changed.");
    assert!(custom.validate().is_ok());
}

#[test]
fn may_delete_refuses_another_name_but_not_missing_names_on_either_side() {
    let plan = Plan::from_value(plan_json()).unwrap();

    // item_1 planned name "Juniper", caller gives another name.
    let renamed = vec![HereNow::named(
        "items",
        Some(1),
        vec!["item_1".into()],
        Some(vec!["Other name".into()]),
    )
    .unwrap()];
    let err = plan.may_delete("example", &renamed).unwrap_err();
    assert!(err.new_ids().is_empty(), "id itself is not new");
    assert_eq!(err.other_names().len(), 1);
    let other = &err.other_names()[0];
    assert_eq!(other.id, "item_1");
    assert_eq!(other.planned_name.as_deref(), Some("Juniper"));
    assert_eq!(other.given_name.as_deref(), Some("Other name"));
    assert_eq!(err.code(), codes::PLAN_CHANGED);
    assert_eq!(err.answer("Names changed.").code, "plan_changed");

    // Input side has no names -> does not refuse.
    let no_names = vec![HereNow::named("items", Some(1), vec!["item_1".into()], None).unwrap()];
    assert_eq!(plan.may_delete("example", &no_names), Ok(()));

    // Plan side row has no names -> does not refuse a named input.
    let mut v = plan_json();
    v["modules"][1]["lost_here"][0] = json!({"what": "chats", "ids": ["c9"]}); // names absent in plan
    let plan_no_names = Plan::from_value(v).unwrap();
    let named_input = vec![HereNow::named(
        "chats",
        Some(1),
        vec!["c9".into()],
        Some(vec!["Any label".into()]),
    )
    .unwrap()];
    assert_eq!(plan_no_names.may_delete("example", &named_input), Ok(()));

    // Per-index pairing: id at position 1 must have name at position 1, not swapped.
    let swapped = vec![HereNow::named(
        "chats",
        Some(2),
        vec!["c1".into(), "c2".into()],
        Some(vec!["Chat two".into(), "Chat one".into()]),
    )
    .unwrap()];
    let swapped_err = plan.may_delete("example", &swapped).unwrap_err();
    assert_eq!(swapped_err.other_names().len(), 2);
    assert!(swapped_err.new_ids().is_empty());
}

#[test]
fn may_delete_large_rows_refuses_hidden_growth_shrink_replacement_and_wrong_kind() {
    let ids: Vec<_> = (0..=200).map(|i| format!("item-{i:03}")).collect();
    let row = HereNow::from_all("items", ids.clone(), None).unwrap();
    let mut plan = Plan::from_value(plan_json()).unwrap();
    plan.modules[1].lost_here = vec![row.clone().try_into().unwrap()];
    assert_eq!(
        plan.may_delete("example", std::slice::from_ref(&row)),
        Ok(())
    );

    let mut added = ids.clone();
    added.push("new-tail".into());
    let mut replaced = ids.clone();
    replaced[200] = "replacement-tail".into();
    for (what, current) in [
        ("items", added),
        ("items", ids[..200].to_vec()),
        ("items", replaced),
        ("another_kind", ids),
    ] {
        let changed = HereNow::from_all(what, current, None).unwrap();
        assert_eq!(changed.ids, row.ids, "the first 200 IDs did not change");
        let err = plan
            .may_delete("example", std::slice::from_ref(&changed))
            .unwrap_err();
        assert_eq!(err.here_now(), std::slice::from_ref(&changed));
        assert_eq!(err.code(), codes::PLAN_CHANGED);
        let mut bytes = Vec::new();
        assert_eq!(err.refusal().write_to(&mut bytes).unwrap(), 1);
        assert_eq!(
            read_lines(&bytes[..], &Call::parse(["/handoff"]).unwrap(), 1)
                .unwrap()
                .answer
                .here_now,
            vec![changed]
        );
    }

    let mut wrong_count = row.clone();
    wrong_count.count = Some(999);
    assert!(plan.may_delete("example", &[wrong_count]).is_err());

    let mut missing_digest = row;
    missing_digest.ids_sha256 = None;
    let err = plan.may_delete("example", &[missing_digest]).unwrap_err();
    assert!(
        err.here_now().is_empty(),
        "do not misstate an invalid count as a complete list"
    );
    assert!(err.refusal().validate().is_ok());
}

#[test]
fn may_delete_large_rows_compares_names_by_visible_id_where_both_are_present() {
    let ids: Vec<_> = (0..=200).map(|i| format!("item-{i:03}")).collect();
    let names: Vec<_> = (0..=200).map(|i| format!("Name {i}")).collect();
    let mut plan = Plan::from_value(plan_json()).unwrap();
    plan.modules[1].lost_here =
        vec![LostHere::from_all("items", ids.clone(), Some(names.clone())).unwrap()];
    let mut reversed_ids = ids.clone();
    reversed_ids.reverse();
    let mut reversed_names = names.clone();
    reversed_names.reverse();
    // Ordering and which IDs are shown may differ; compare names by ID.
    let same =
        HereNow::from_all("items", reversed_ids.clone(), Some(reversed_names.clone())).unwrap();
    assert_eq!(plan.may_delete("example", &[same]), Ok(()));
    reversed_names[1] = "Renamed".into();
    let renamed = HereNow::from_all("items", reversed_ids, Some(reversed_names)).unwrap();
    let err = plan
        .may_delete("example", std::slice::from_ref(&renamed))
        .unwrap_err();
    assert!(err.new_ids().is_empty());
    assert_eq!(err.other_names()[0].id, "item-199");
    assert_eq!(
        err.other_names()[0].planned_name.as_deref(),
        Some("Name 199")
    );
    assert_eq!(err.other_names()[0].given_name.as_deref(), Some("Renamed"));
    let no_names = HereNow::from_all("items", ids, None).unwrap();
    assert_eq!(plan.may_delete("example", &[no_names]), Ok(()));
    plan.modules[1].lost_here[0].names = None;
    assert_eq!(plan.may_delete("example", &[renamed]), Ok(()));
}

#[test]
fn lost_here_rows_are_validated_on_plan_read_and_write() {
    let rows = [
        json!({"what":"items", "ids":["a"], "count":2}),
        json!({"what":"items", "ids":["a"], "count":201, "ids_sha256":"0".repeat(64)}),
        json!({"what":"items", "ids":["a", "a"]}),
        json!({"what":"items", "ids":["a\nb"]}),
    ];
    for row in rows {
        let mut value = plan_json();
        value["modules"][0]["lost_here"][0] = row.clone();
        assert!(matches!(
            Plan::from_value(value),
            Err(cortexkit_restore::plan::PlanError::InvalidLostHere { .. })
        ));
        let mut plan = Plan::from_value(plan_json()).unwrap();
        plan.modules[0].lost_here = vec![serde_json::from_value(row).unwrap()];
        assert!(plan.canonical_bytes().is_err());
        assert!(serde_json::to_value(&plan).is_err());
        let request = HereNow::from_all("items", vec!["a".into()], None).unwrap();
        assert!(plan.may_delete("example", &[request]).is_err());
    }
}

#[test]
fn plans_distinguish_unknown_module_bytes_from_zero_and_space_bounds_from_exact_totals() {
    let mut value = plan_json();
    value["modules"][0].as_object_mut().unwrap().remove("bytes");
    value["modules"][1]["bytes"] = json!(0);
    value["space"][0]["at_least"] = json!(true);
    let mut plan = Plan::from_value(value.clone()).unwrap();
    assert_eq!(plan.modules[0].bytes, None);
    assert_eq!(plan.modules[1].bytes, Some(0));
    assert_eq!(plan.space[0].at_least, Some(true));
    assert_eq!(
        plan.space[0].needed_bytes,
        value["space"][0]["needed_bytes"].as_u64().unwrap()
    );
    assert_eq!(
        plan.canonical_bytes().unwrap(),
        serde_jcs::to_vec(&value).unwrap()
    );

    plan.modules[0].bytes = Some(0);
    plan.modules[1].bytes = None;
    plan.space[0].at_least = None;
    let written = serde_json::to_value(&plan).unwrap();
    assert_eq!(written["modules"][0]["bytes"], 0);
    assert!(written["modules"][1].get("bytes").is_none());
    assert!(written["space"][0].get("at_least").is_none());
    assert_eq!(Plan::from_value(written).unwrap(), plan);
}

#[test]
fn plan_module_struct_and_lost_computer_types_are_public_and_constructible() {
    let m = PlanModule {
        module: "x".into(),
        version: "1.0.0".into(),
        how: How::Running,
        after: Vec::new(),
        replaces: Replaces::Entries,
        bytes: Some(0),
        entries: Vec::new(),
        comes_back: Vec::new(),
        lost_here: vec![LostHere::from_all("items", vec!["i".into()], None).unwrap()],
        extra: Default::default(),
    };
    assert_eq!(m.lost_here[0].ids, vec!["i".to_owned()]);
    let lost = LostComputer {
        name: "Desk".into(),
        machine_id: "m1".into(),
        account_device: None,
        extra: Default::default(),
    };
    assert!(lost.account_device.is_none());
}

#[test]
fn decoded_plan_digest_matches_received_json_with_explicit_empty_or_null_members_and_tracks_edits()
{
    let raw = concat!(
        r#"{"schema":"cortexkit.restore-plan/v1","this_computer":false,"lost":{"name":"Study","machine_id":"m","account_device":null},"#,
        r#""here":{"machine_id":"h"},"joined":false,"backup":{"account_id":"a","device":"d","manifest_id":"m","commit_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","made_at_ms":1},"modules":[],"secrets":{},"left_out":[],"space":[]}"#
    );
    let value: Value = serde_json::from_str(raw).unwrap();
    let expected_canon = serde_jcs::to_vec(&value).unwrap();
    let mut plan = Plan::from_slice(raw.as_bytes()).unwrap();
    assert_eq!(plan.canonical_bytes().unwrap(), expected_canon);
    assert_eq!(
        plan.canonical_digest().unwrap(),
        format!("{:x}", Sha256::digest(&expected_canon))
    );

    // Editing a typed field switches to freshly serialized canonical bytes.
    plan.this_computer = true;
    assert_ne!(plan.canonical_bytes().unwrap(), expected_canon);
    // Re-decoding the canonical bytes again yields the edited plan's own digest.
    let redecoded = Plan::from_slice(&plan.canonical_bytes().unwrap()).unwrap();
    assert_eq!(
        redecoded.canonical_digest().unwrap(),
        plan.canonical_digest().unwrap()
    );
}
