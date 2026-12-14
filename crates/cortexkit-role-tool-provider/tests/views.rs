use cortexkit_role_tool_provider::{
    catalog::CatalogTool,
    describe::{check_describe, Major, RoleDescribe},
    ops,
    views::{
        FieldKind, RecordSchema, Summary, SummaryCase, SummaryForm, SummaryWhat, SummaryWhen,
        ViewChange, ViewEntry, ViewHalfOf, ViewManifest, ViewRead, ViewReadFrom, ViewReadIds,
        ViewTool, ViewsReply, ViewsRequest,
    },
    PROVIDES, TOOL_VIEWS_CAPABILITY,
};
use serde_json::{json, Value};

const VIEW_TOOLS_JSON: &str = include_str!("../test-vectors/tool-provider-v1/view-tools.json");

fn fixture() -> Value {
    serde_json::from_str(include_str!("../test-vectors/tool-provider-v1/views.json")).unwrap()
}

fn summary_fixture() -> Value {
    serde_json::from_str(include_str!(
        "../test-vectors/tool-provider-v1/view-summary.json"
    ))
    .unwrap()
}

fn edited_view(fixture: &Value, edit: &Value) -> Value {
    let mut view = fixture["view"].clone();
    let path = edit["path"].as_str().unwrap();
    if let Some(replacement) = edit.get("replace") {
        *view.pointer_mut(path).unwrap() = replacement.clone();
    } else {
        let (parent, member) = path.rsplit_once('/').unwrap();
        view.pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(member)
            .unwrap();
    }
    view
}

#[test]
fn legacy_views_keep_their_exact_json_bytes() {
    let wire = r#"{"views":{"pin:command:1":{"record_schema":{"name":"command","revision":1,"fields":{"exit_code":"integer","paths":"project_path","ready":"boolean"}},"reads":[{"op":"command.output","max_items":100}],"template":{"registry":"command-row","revision":1}},"pin:missing":"unknown"}}"#;
    let reply: ViewsReply = serde_json::from_str(wire).unwrap();
    assert_eq!(serde_json::to_string(&reply).unwrap(), wire);
    let display = ViewsReply::decode_for_display(wire.as_bytes()).unwrap();
    assert_eq!(serde_json::to_string(&display).unwrap(), wire);
}

#[test]
fn summary_words_keep_the_valid_view_and_drop_only_invalid_summaries() {
    let fixture = summary_fixture();
    let pin = fixture["pin"].as_str().unwrap();
    let request = ViewsRequest::new(vec![pin.into()]);
    let wire = json!({"views": {pin: fixture["view"]}});
    let valid: ViewsReply = serde_json::from_value(wire.clone()).unwrap();
    valid.validate_writer_for(&request).unwrap();
    assert_eq!(serde_json::to_value(&valid).unwrap(), wire);
    assert_eq!(
        ViewsReply::decode_for_display(&serde_json::to_vec(&wire).unwrap()).unwrap(),
        valid
    );

    for edit in fixture["summary_refusals"].as_array().unwrap() {
        let mut view = edited_view(&fixture, edit);
        let wire = json!({"views": {pin: view}});
        let strict = serde_json::from_value::<ViewsReply>(wire.clone());
        if edit["decode_error"] == true {
            assert!(strict.is_err(), "{edit}");
        } else {
            let error = strict.unwrap().validate_writer_for(&request).unwrap_err();
            assert_eq!(error.code, "invalid_request");
            assert_eq!(
                error.detail.unwrap()["field"],
                format!("views.{pin}.{}", edit["field"].as_str().unwrap())
            );
        }
        let kept = ViewsReply::decode_for_display(&serde_json::to_vec(&wire).unwrap()).unwrap();
        kept.validate_for(&request).unwrap();
        if edit["reader_keeps"] == true {
            let ViewEntry::Manifest(kept_view) = &kept.views[pin] else {
                panic!("expected a view")
            };
            let case = &kept_view.summary.as_ref().unwrap().cases[0];
            assert_eq!(case.kind.as_deref(), Some("future_kind"));
            assert_eq!(case.display_kind(), "other");
        } else {
            view.as_object_mut().unwrap().remove("summary");
        }
        assert_eq!(
            serde_json::to_value(&kept).unwrap(),
            json!({"views": {pin: view}}),
            "{edit}"
        );
    }
}

#[test]
fn summary_words_check_scalar_and_case_count_boundaries() {
    let schema = RecordSchema::new(
        "command",
        1,
        [
            ("action".into(), FieldKind::Code),
            ("path".into(), FieldKind::ProjectPath),
        ]
        .into(),
    );
    let mut case = SummaryCase::new("猫".repeat(40), " Reading ");
    case.when = Some(SummaryWhen::new("action", json!(vec!["read"; 16])));
    case.what = Some(SummaryWhat::new("path", Some(SummaryForm::FileName)));
    let mut summary = Summary::new(vec![case; 32]);
    assert_eq!(summary.cases[0].display_kind(), "other");
    for kind in [
        "command",
        "edit",
        "read",
        "worker",
        "message",
        "housekeeping",
        "other",
    ] {
        summary.cases[0].kind = Some(kind.into());
        summary.validate_for(&schema).unwrap();
        assert_eq!(summary.cases[0].display_kind(), kind);
    }
    summary.cases.push(summary.cases[0].clone());
    assert_eq!(summary.validate_for(&schema).unwrap_err().field, "summary");
    summary.cases.pop();
    summary.cases[0].verb.push('猫');
    assert_eq!(
        summary.validate_for(&schema).unwrap_err().field,
        "summary[0].verb"
    );
    summary.cases[0].verb = "Read".into();
    summary.cases[0].when = Some(SummaryWhen::new("action", json!(vec!["read"; 17])));
    assert_eq!(
        summary.validate_for(&schema).unwrap_err().field,
        "summary[0].when.is"
    );
    summary.cases[0].when = Some(SummaryWhen::new("action", json!("read")));
    summary.cases[0].what = Some(SummaryWhat::new("action", Some(SummaryForm::Text)));
    summary.validate_for(&schema).unwrap();
}

#[test]
fn named_view_reads_validate_shape_and_preserve_extensions() {
    let fixture = summary_fixture();
    let pin = fixture["pin"].as_str().unwrap();
    let request = ViewsRequest::new(vec![pin.into()]);
    for edit in fixture["read_refusals"].as_array().unwrap() {
        let view = edited_view(&fixture, edit);
        let wire = json!({"views": {pin: view}});
        let strict = serde_json::from_value::<ViewsReply>(wire.clone());
        if edit["decode_error"] == true {
            assert!(strict.is_err(), "{edit}");
            assert!(ViewsReply::decode_for_display(&serde_json::to_vec(&wire).unwrap()).is_err());
        } else {
            let reply = strict.unwrap();
            for result in [
                reply.validate_for(&request),
                reply.validate_writer_for(&request),
            ] {
                let error = result.unwrap_err();
                assert_eq!(error.code, "invalid_request");
                assert_eq!(
                    error.detail.unwrap()["field"],
                    format!("views.{pin}.{}", edit["field"].as_str().unwrap())
                );
            }
        }
    }
    for (source, token) in [
        (ViewReadFrom::Input, "input"),
        (ViewReadFrom::Record, "record"),
        (ViewReadFrom::Completion, "completion"),
        (ViewReadFrom::Detail, "detail"),
    ] {
        let name = "a".repeat(64);
        let mut read =
            ViewRead::new("fetch_items").with_ids(&name, ViewReadIds::new(source, "ids"));
        read.extensions
            .insert("future".into(), json!({"opaque":true}));
        let wire = json!({"op":"fetch_items","name":name,"ids":{"from":token,"field":"ids"},"future":{"opaque":true}});
        assert_eq!(serde_json::to_value(&read).unwrap(), wire);
        assert_eq!(serde_json::from_value::<ViewRead>(wire).unwrap(), read);
        let mut view: ViewManifest = serde_json::from_value(fixture["view"].clone()).unwrap();
        view.reads = vec![read];
        let mut reply = ViewsReply::new([(pin.into(), ViewEntry::Manifest(view))].into());
        reply.validate_writer_for(&request).unwrap();
        let Some(ViewEntry::Manifest(view)) = reply.views.get_mut(pin) else {
            panic!("expected a view")
        };
        view.reads[0].name.as_mut().unwrap().push('a');
        assert!(reply.validate_writer_for(&request).is_err());
    }
}

#[test]
fn view_revisions_allow_only_read_prefix_growth_and_revisioned_summaries() {
    let fixture = summary_fixture();
    let kept: ViewManifest = serde_json::from_value(fixture["view"].clone()).unwrap();
    let mut appended = kept.clone();
    appended.reads.push(ViewRead::new("extra.read"));
    assert_eq!(appended.compare_with_kept(&kept), ViewChange::Conflict);
    let appended = appended.with_template_revision(3);
    assert_eq!(appended.compare_with_kept(&kept), ViewChange::NewerTemplate);
    assert_eq!(kept.compare_with_kept(&appended), ViewChange::Stale);

    let mut reordered = appended.clone();
    reordered.reads.swap(0, 1);
    let mut removed = appended.clone();
    removed.reads.remove(0);
    let mut changed = appended.clone();
    changed.reads[0]
        .extensions
        .insert("max_items".into(), json!(101));
    let mut inserted_first = appended.clone();
    inserted_first.reads.rotate_right(1);
    for incompatible in [reordered, removed, changed, inserted_first] {
        assert_eq!(incompatible.compare_with_kept(&kept), ViewChange::Conflict);
        assert_eq!(kept.compare_with_kept(&incompatible), ViewChange::Conflict);
    }

    let mut revised = kept.clone();
    revised.summary.as_mut().unwrap().cases[0].now = "Opening".into();
    assert_eq!(revised.compare_with_kept(&kept), ViewChange::Conflict);
    assert_eq!(
        revised.with_template_revision(3).compare_with_kept(&kept),
        ViewChange::NewerTemplate
    );
    let mut absent = kept.clone();
    absent.summary = None;
    assert_eq!(absent.compare_with_kept(&kept), ViewChange::Conflict);
    assert_eq!(kept.compare_with_kept(&absent), ViewChange::Conflict);
}

#[test]
fn display_and_provider_view_vectors_are_identical() {
    assert_eq!(
        include_str!("../test-vectors/tool-provider-v1/views.json"),
        cortexkit_role_tool_display::vectors::VIEWS_JSON
    );
}

#[test]
fn shared_views_vectors_validate_and_round_trip() {
    let fixture = fixture();
    let request: ViewsRequest = serde_json::from_value(fixture["request"].clone()).unwrap();
    request.validate().unwrap();
    let reply: ViewsReply = serde_json::from_value(fixture["reply"].clone()).unwrap();
    reply.validate_for(&request).unwrap();
    assert_eq!(serde_json::to_value(&reply).unwrap(), fixture["reply"]);
    assert!(matches!(reply.views["pin:missing"], ViewEntry::Unknown));
    for case in fixture["invalid_requests"].as_array().unwrap() {
        let request: ViewsRequest = serde_json::from_value(case.clone()).unwrap();
        let error = request.validate().unwrap_err();
        assert_eq!(error.code, "invalid_request");
        assert_eq!(error.detail.unwrap()["field"], case["field"]);
    }
    for case in fixture["invalid_replies"].as_array().unwrap() {
        if let Ok(reply) = serde_json::from_value::<ViewsReply>(case.clone()) {
            assert!(reply.validate_for(&request).is_err(), "{case}");
        }
    }
}

#[test]
fn view_halves_validate_reader_and_writer_vectors() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../test-vectors/tool-provider-v1/view-halves.json"
    ))
    .unwrap();
    let pin = fixture["pin"].as_str().unwrap();
    let request = ViewsRequest::new(vec![pin.into()]);

    for case in fixture["cases"].as_array().unwrap() {
        let wire = json!({"views": {pin: case["view"]}});
        let reply: ViewsReply = serde_json::from_value(wire.clone()).unwrap();
        for (result, field) in [
            (reply.validate_for(&request), "reader_error_field"),
            (reply.validate_writer_for(&request), "writer_error_field"),
        ] {
            if let Some(expected) = case[field].as_str() {
                let error = result.expect_err(case["name"].as_str().unwrap());
                assert_eq!(error.code, "invalid_request", "{}", case["name"]);
                assert_eq!(error.detail.unwrap()["field"], expected, "{}", case["name"]);
            } else {
                assert!(result.is_ok(), "{}: {result:?}", case["name"]);
            }
        }
        if case["reader_error_field"].is_null() {
            assert_eq!(serde_json::to_value(&reply).unwrap(), wire);
        }
    }
}

#[test]
fn view_halves_use_template_revision_to_refresh_a_kept_view() {
    let kept: ViewManifest =
        serde_json::from_value(view_tools_fixture()["cases"][2]["view"].clone()).unwrap();
    assert!(kept.half_of.is_none());
    let fetched = kept
        .clone()
        .with_half_of(ViewHalfOf::new("ask_answer", None));
    assert_eq!(fetched.compare_with_kept(&kept), ViewChange::Same);
    let revised = fetched.with_template_revision(1);
    assert_eq!(revised.compare_with_kept(&kept), ViewChange::NewerTemplate);
    assert_eq!(
        serde_json::to_value(&revised).unwrap()["half_of"],
        json!({"kind": "ask_answer"})
    );
}

#[test]
fn pin_count_and_opaque_bounds_are_enforced() {
    ViewsRequest::new(vec![]).validate().unwrap();
    ViewsRequest::new(vec!["pin:1".into(); 64])
        .validate()
        .unwrap();
    let error = ViewsRequest::new(vec!["pin:1".into(); 65])
        .validate()
        .unwrap_err();
    assert_eq!(error.detail.unwrap()["field"], "pins");
    assert!(ViewsRequest::new(vec!["x".repeat(257)]).validate().is_err());
}

#[test]
fn views_are_opt_in_without_changing_required_ops_or_existing_shapes() {
    let major = Major {
        version: PROVIDES.into(),
        ops: vec![ops::ROLE_DESCRIBE.into(), ops::TOOL_CATALOG.into()],
        stability: "alpha".into(),
    };
    let old = RoleDescribe::new(vec![major.clone()], "1");
    check_describe(&serde_json::to_value(&old).unwrap()).unwrap();
    let mut new = old
        .clone()
        .with_capabilities(vec![TOOL_VIEWS_CAPABILITY.into()]);
    new.majors[0].ops.push(ops::TOOL_VIEWS.into());
    check_describe(&serde_json::to_value(&new).unwrap()).unwrap();
    assert_eq!(
        cortexkit_role_tool_provider::REQUIRED_OPS,
        &["role.describe", "tool.catalog"]
    );
    assert_eq!(
        serde_json::to_value(old).unwrap(),
        json!({
            "majors":[{"version":"tool-provider/v1","ops":["role.describe","tool.catalog"],"stability":"alpha"}],
            "implementation_version":"1", "capabilities":[]
        })
    );
}

#[test]
fn constructors_preserve_read_extensions_and_opaque_templates() {
    let fixture = fixture();
    let schema =
        serde_json::from_value(fixture["reply"]["views"]["pin:command:1"]["record_schema"].clone())
            .unwrap();
    let mut read = ViewRead::new("command.output");
    read.extensions
        .insert("future".into(), json!({"opaque":true}));
    let manifest = ViewManifest::new(schema, vec![read], json!([null, "opaque", {"unknown":2}]));
    let value = serde_json::to_value(&manifest).unwrap();
    assert_eq!(value["reads"][0]["future"], json!({"opaque":true}));
    let reply = ViewsReply::new([("pin:1".into(), ViewEntry::Manifest(manifest))].into());
    reply
        .validate_for(&ViewsRequest::new(vec!["pin:1".into()]))
        .unwrap();
    assert_eq!(
        serde_json::from_value::<ViewsReply>(serde_json::to_value(&reply).unwrap()).unwrap(),
        reply
    );
}

#[test]
fn views_compare_changes_against_the_kept_revision() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../test-vectors/tool-provider-v1/view-revisions.json"
    ))
    .unwrap();
    let base: ViewManifest = serde_json::from_value(fixture["kept"].clone()).unwrap();
    assert_eq!(base.template_revision, 0);
    // Revision 0 is omitted, so a view without revisions has the same members.
    assert_eq!(serde_json::to_value(&base).unwrap(), fixture["kept"]);
    for case in fixture["cases"].as_array().unwrap() {
        let fetched: ViewManifest = serde_json::from_value(case["fetched"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&fetched).unwrap(), case["fetched"]);
        let kept = base
            .clone()
            .with_template_revision(case["kept_revision"].as_u64().unwrap_or(0));
        let expected = match case["change"].as_str().unwrap() {
            "same" => ViewChange::Same,
            "newer_template" => ViewChange::NewerTemplate,
            "stale" => ViewChange::Stale,
            "conflict" => ViewChange::Conflict,
            other => panic!("unknown change {other}"),
        };
        assert_eq!(
            fetched.compare_with_kept(&kept),
            expected,
            "{}",
            case["name"]
        );
    }
}

fn view_tools_fixture() -> Value {
    serde_json::from_str(VIEW_TOOLS_JSON).unwrap()
}

#[test]
fn view_tool_vectors_are_identical_in_both_packages() {
    assert_eq!(
        VIEW_TOOLS_JSON,
        cortexkit_role_tool_display::vectors::VIEW_TOOLS_JSON
    );
}

#[test]
fn view_tool_pins_match_the_published_vectors() {
    for case in view_tools_fixture()["cases"].as_array().unwrap() {
        let view: ViewManifest = serde_json::from_value(case["view"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&view).unwrap(), case["view"]);
        let pin = case["pin"].as_str().unwrap();
        match case["check"].as_str().unwrap() {
            "present" => {
                assert_eq!(
                    view.tool.as_ref().unwrap().schema_pin().unwrap(),
                    case["computed_pin"]
                );
                assert!(view.check_pin(pin).unwrap(), "{}", case["name"]);
            }
            "mismatch" => {
                assert_eq!(
                    view.tool.as_ref().unwrap().schema_pin().unwrap(),
                    case["computed_pin"]
                );
                let error = view.check_pin(pin).unwrap_err();
                assert_eq!(error.code, "invalid_request");
                assert_eq!(error.detail.unwrap()["field"], "tool");
            }
            "absent" => assert!(!view.check_pin(pin).unwrap(), "{}", case["name"]),
            other => panic!("unknown pin check {other}"),
        }
        // Reply shape validation stays separate from per-view authorization.
        ViewsReply::new([(pin.into(), ViewEntry::Manifest(view))].into())
            .validate_for(&ViewsRequest::new(vec![pin.into()]))
            .unwrap();
    }
}

#[test]
fn view_tool_absence_preserves_exact_serialized_bytes() {
    let fixture = view_tools_fixture();
    let case = &fixture["cases"][2];
    let decoded: ViewManifest = serde_json::from_value(case["view"].clone()).unwrap();
    assert!(decoded.tool.is_none());
    let constructed = ViewManifest::new(decoded.record_schema.clone(), vec![], Value::Null);
    assert_eq!(decoded, constructed);
    let expected = case["encoded"].as_str().unwrap().as_bytes();
    assert_eq!(serde_json::to_vec(&decoded).unwrap(), expected);
    assert_eq!(serde_json::to_vec(&constructed).unwrap(), expected);
}

#[test]
fn view_tool_reuses_catalog_fields_and_structural_digest() {
    let fixture = view_tools_fixture();
    let case = &fixture["cases"][0];
    let view: ViewManifest = serde_json::from_value(case["view"].clone()).unwrap();
    let expected = case["pin"].as_str().unwrap();
    let catalog_tool = CatalogTool::new(
        "example:run",
        "not trusted by ViewTool",
        1,
        json!({"type":"object", "description":"Not part of the structural digest"}),
    );
    let tool = ViewTool::from(&catalog_tool);
    assert_eq!(tool.name, catalog_tool.name);
    assert_eq!(tool.input_schema, catalog_tool.input_schema);
    assert_eq!(tool.semantics, catalog_tool.semantics);
    assert_eq!(tool.schema_pin().unwrap(), expected);
    let updated = view.with_tool(tool);
    assert!(updated.check_pin(expected).unwrap());

    let tool = updated.tool.as_ref().unwrap();
    for changed in [
        ViewTool::new("another", tool.input_schema.clone(), tool.semantics),
        ViewTool::new(
            &tool.name,
            json!({"type":"object", "required":["path"]}),
            tool.semantics,
        ),
        ViewTool::new(&tool.name, tool.input_schema.clone(), tool.semantics + 1),
    ] {
        assert!(updated
            .clone()
            .with_tool(changed)
            .check_pin(expected)
            .is_err());
    }
}

#[test]
fn view_tool_invalid_definitions_cannot_match_a_pin() {
    let fixture = view_tools_fixture();
    let case = &fixture["cases"][0];
    let view: ViewManifest = serde_json::from_value(case["view"].clone()).unwrap();
    for name in [String::new(), "x".repeat(257)] {
        let tool = ViewTool::new(name, json!({"type":"object"}), 1);
        assert!(tool.schema_pin().is_err());
        assert!(view
            .clone()
            .with_tool(tool)
            .check_pin(case["pin"].as_str().unwrap())
            .is_err());
    }
}
