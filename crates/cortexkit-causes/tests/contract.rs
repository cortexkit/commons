use cortexkit_causes::{
    compatible, AllowError, Cause, CauseDefinition, CauseError, CauseList, Causes, Group,
    ListError, Problem, Started, StaticCauseDefinition, StaticCauseList, StaticValueSpec, ThingOf,
    Value, ValueSpec, ValueType, MAX_CAUSES, MAX_SAFE_INTEGER, MAX_VALUES,
};
use serde_json::{json, Value as JsonValue};

fn sample_list() -> CauseList {
    CauseList::new("insula")
        .with_cause(
            CauseDefinition::new(
                "two_keys_stored",
                Group::SIGN_IN,
                "Two keys are saved for one provider. Remove one of them.",
            )
            .with_value(ValueSpec::thing("provider", "provider"))
            .with_value(ValueSpec::new("count", ValueType::Count).optional()),
        )
        .with_cause(
            CauseDefinition::new(
                "mode_not_allowed",
                Group::INPUT,
                "This mode cannot be used here. Choose one of the listed modes.",
            )
            .with_value(ValueSpec::choice("mode", ["expired", "revoked"])),
        )
        .with_cause(
            CauseDefinition::new(
                "all_parts",
                Group::OTHER,
                "Check the listed parts and retry.",
            )
            .with_values([
                ValueSpec::new("part_name", ValueType::Name),
                ValueSpec::new("part_names", ValueType::Names),
                ValueSpec::new("said", ValueType::Quote),
                ValueSpec::new("size", ValueType::Size),
                ValueSpec::new("cost", ValueType::Money),
                ValueSpec::new("at", ValueType::Time),
                ValueSpec::new("took", ValueType::Duration),
            ]),
        )
}

fn two_keys_cause() -> Cause {
    Cause::new("two_keys_stored", Group::SIGN_IN).with_value("provider", Value::thing("prov-1"))
}

// ---------------------------------------------------------------------------
// Tests for the five core rules that every module relies on.
// ---------------------------------------------------------------------------

#[test]
fn allows_rejects_a_missing_required_value() {
    let list = sample_list();
    let full = two_keys_cause().with_value("count", Value::count(2));
    assert_eq!(list.allows(&full), Ok(()));

    // Only `provider` (required) is missing; `count` is optional.
    let missing = Cause::new("two_keys_stored", Group::SIGN_IN);
    assert!(matches!(
        list.allows(&missing),
        Err(AllowError::MissingValue { ref code, ref value })
            if code == "two_keys_stored" && value == "provider"
    ));
}

#[test]
fn from_detail_skips_one_bad_entry_without_dropping_the_list() {
    let detail = json!({
        "causes": [
            {"code": "first_cause", "group": "limit"},
            {"code": "9bad", "group": "limit"},
            {"code": "last_cause", "group": "disk"}
        ]
    });
    let causes = Causes::from_detail(&detail).expect("valid entries survive one bad entry");
    let codes: Vec<&str> = causes.iter().map(|c| c.code.as_str()).collect();
    assert_eq!(codes, ["first_cause", "last_cause"]);
}

#[test]
fn compatible_rejects_a_removed_code() {
    let old = sample_list();
    assert_eq!(compatible(&old, &old), Vec::<Problem>::new());

    // Only `two_keys_stored` removed; everything else unchanged.
    let mut new = old.clone();
    new.causes.retain(|entry| entry.code != "two_keys_stored");
    let problems = compatible(&old, &new);
    assert!(
        problems
            .iter()
            .any(|p| matches!(p, Problem::RemovedCode { code } if code == "two_keys_stored")),
        "removed code must be reported, got {problems:?}"
    );
}

#[test]
fn to_json_sorts_codes_not_insertion_order() {
    let def_a = || {
        CauseDefinition::new("alpha_code", "limit", "A happened. Do B.")
            .with_value(ValueSpec::thing("provider", "provider"))
    };
    let def_b = || {
        CauseDefinition::new("beta_code", "disk", "Disk full. Free space.")
            .with_value(ValueSpec::new("size", ValueType::Size))
    };

    let ab = CauseList::new("insula")
        .with_cause(def_a())
        .with_cause(def_b());
    let ba = CauseList::new("insula")
        .with_cause(def_b())
        .with_cause(def_a());

    let json_ab = ab.to_json();
    let json_ba = ba.to_json();
    assert_eq!(json_ab, json_ba, "insertion order must not change bytes");

    let parsed: JsonValue = serde_json::from_str(&json_ab).expect("valid json");
    let codes: Vec<&str> = parsed["causes"]
        .as_array()
        .expect("causes array")
        .iter()
        .map(|entry| entry["code"].as_str().expect("code string"))
        .collect();
    assert_eq!(codes, ["alpha_code", "beta_code"]);
}

#[test]
fn passed_on_fills_the_origins_missing_module() {
    let origin = Causes::new(vec![
        Cause::new("origin_first", Group::LIMIT),
        Cause::new("origin_second", Group::SIGN_IN).with_module("already_set"),
    ])
    .expect("two causes");
    let own = Cause::new("own_cause", Group::CONNECTION);

    let combined = origin.passed_on(own, "origin-mod");
    assert_eq!(combined.len(), 3);
    assert_eq!(combined[0].code, "own_cause");
    assert_eq!(combined[0].module, None, "own entry is left as given");
    assert_eq!(combined[1].code, "origin_first");
    assert_eq!(
        combined[1].module.as_deref(),
        Some("origin-mod"),
        "origin module must be filled when absent"
    );
    assert_eq!(
        combined[2].module.as_deref(),
        Some("already_set"),
        "an existing origin module is kept as it came"
    );
}

// ---------------------------------------------------------------------------
// Lenient readers and writers.
// ---------------------------------------------------------------------------

#[test]
fn from_detail_handles_missing_non_array_and_all_invalid() {
    assert_eq!(Causes::from_detail(&json!(null)), None);
    assert_eq!(Causes::from_detail(&json!("text")), None);
    assert_eq!(Causes::from_detail(&json!([1, 2])), None);
    assert_eq!(Causes::from_detail(&json!({})), None);
    assert_eq!(Causes::from_detail(&json!({"causes": []})), None);
    assert_eq!(Causes::from_detail(&json!({"causes": "x"})), None);
    assert_eq!(
        Causes::from_detail(&json!({"causes": [{"group": "limit"}, {"code": "9x"}]})),
        None
    );
    // `detail.cause` (plain word) is not `detail.causes`.
    assert_eq!(Causes::from_detail(&json!({"cause": "limit"})), None);

    // A causes list never holds 0 or more than 8 entries through any constructor.
    assert_eq!(Causes::new(Vec::new()), Err(CauseError::EmptyCauses));
    let nine = vec![two_keys_cause(); MAX_CAUSES + 1];
    assert_eq!(
        Causes::new(nine),
        Err(CauseError::TooManyCauses {
            count: MAX_CAUSES + 1
        })
    );
}

#[test]
fn from_detail_keeps_unknown_members_values_started_and_caps_at_eight() {
    let mut array = Vec::new();
    for i in 0..12 {
        array.push(json!({
            "code": format!("cause_{i}"),
            "group": "group_from_the_future",
            "unknown_member": [1, 2, 3],
            "module": "other-mod",
            "started": "future_started",
            "values": {"weird": {"no_such": "form"}, "neg": -5, "name": "ok"}
        }));
    }
    let detail = json!({"causes": array, "detail_extra": true});
    let causes = Causes::from_detail(&detail).expect("keeps first 8 valid entries");
    assert_eq!(causes.len(), MAX_CAUSES);
    assert_eq!(causes[0].code, "cause_0");
    assert_eq!(causes[7].code, "cause_7");

    let first = &causes[0];
    assert_eq!(first.group.as_str(), "group_from_the_future");
    assert!(!first.group.known());
    assert_eq!(first.group.for_reader(), Group::OTHER);
    assert_eq!(first.group_for_reader(), "other");
    assert_eq!(first.module.as_deref(), Some("other-mod"));
    assert_eq!(
        first.started.as_ref().map(Started::as_str),
        Some("future_started")
    );

    // Bad value forms are kept verbatim, not silently dropped.
    assert_eq!(first.values["neg"].to_json(), json!(-5));
    assert_eq!(first.values["weird"].to_json(), json!({"no_such": "form"}));
    // Strict producer check catches what the lenient reader kept.
    assert!(first.check().is_err());

    // Round-trip through JSON keeps every entry and value byte value.
    let round = serde_json::to_value(&causes).expect("serialize Causes");
    let re_read = Causes::from_detail(&json!({"causes": round})).expect("re-read");
    assert_eq!(re_read, causes);
    assert_eq!(
        serde_json::from_value::<Causes>(round).expect("serde Causes"),
        causes
    );

    // Strict serde on Causes refuses 0 or 9 entries without panicking.
    assert!(serde_json::from_value::<Causes>(json!([])).is_err());
    let nine_json = vec![json!({"code": "a", "group": "g"}); 9];
    assert!(serde_json::from_value::<Causes>(JsonValue::Array(nine_json)).is_err());
}

#[test]
fn add_to_detail_preserves_existing_members_and_plain_cause() {
    let causes = Causes::from(two_keys_cause());
    let original_detail = json!({
        "field": "api_key",
        "cause": "a plain word, not an array",
        "causes": [{"code": "old_entry", "group": "other"}]
    });
    let written = causes.add_to_detail(Some(original_detail.clone()));
    assert_eq!(written["field"], "api_key");
    assert_eq!(written["cause"], "a plain word, not an array");
    assert_eq!(written["causes"].as_array().expect("array").len(), 1);
    assert_eq!(Causes::from_detail(&written), Some(causes.clone()));

    // Placed back into an error, outer code and message never change.
    let mut error = json!({
        "code": "outer_code_stays",
        "message": "English for the repairer",
        "detail": original_detail
    });
    let outer_before = (error["code"].clone(), error["message"].clone());
    error["detail"] = causes.add_to_detail(error.get("detail").cloned());
    assert_eq!(
        (error["code"].clone(), error["message"].clone()),
        outer_before
    );

    // Non-object or missing detail becomes a fresh object carrying causes.
    for input in [
        None,
        Some(json!(null)),
        Some(json!("plain string")),
        Some(json!(42)),
    ] {
        let value = causes.add_to_detail(input);
        assert!(value.is_object(), "result is an object: {value}");
        assert_eq!(Causes::from_detail(&value), Some(causes.clone()));
    }

    // Row / health / notice helpers work beside state, summary or text.
    let row = json!({"state": "failed", "summary": "Two things", "causes": [two_keys_cause().to_json_value()]});
    let read_row = Causes::from_object(&row).expect("row causes");
    let written_row = read_row.add_to_object(Some(row.clone()));
    assert_eq!(written_row, row);
}

#[test]
fn passed_on_caps_at_eight_and_handles_absent_origin() {
    let origin = Causes::new(
        (0..MAX_CAUSES)
            .map(|i| Cause::new(format!("origin_{i}"), "limit"))
            .collect(),
    )
    .expect("8 origin causes");
    let combined = origin.passed_on(Cause::new("own", "connection"), "origin");
    assert_eq!(combined.len(), MAX_CAUSES);
    assert_eq!(combined[0].code, "own");
    assert_eq!(combined[7].code, "origin_6");
    assert!(combined
        .iter()
        .skip(1)
        .all(|c| c.module.as_deref() == Some("origin")));

    let only_own = Causes::pass_on(Cause::new("own", "connection"), None, "origin");
    assert_eq!(only_own.len(), 1);
    assert_eq!(only_own[0].code, "own");
}

// ---------------------------------------------------------------------------
// Strict checks on Cause.
// ---------------------------------------------------------------------------

#[test]
fn cause_check_enforces_code_module_group_and_value_rules() {
    let base = || Cause::new("a", "sign_in");
    assert!(base().check().is_ok());
    assert!(Cause::new("a".repeat(64), "g").check().is_ok());
    for bad in ["", "_x", "9x", "A_x", "a-b", "é", "a".repeat(65).as_str()] {
        assert!(
            matches!(
                Cause::new(bad, "sign_in").check(),
                Err(CauseError::InvalidCode { .. })
            ),
            "code {bad:?} should fail"
        );
    }

    assert!(Cause::new("ok_code", "g")
        .with_module("mod-1")
        .check()
        .is_ok());
    for bad_mod in ["", "bad_mod", "Upper", "a".repeat(65).as_str()] {
        assert!(matches!(
            Cause::new("ok_code", "g").with_module(bad_mod).check(),
            Err(CauseError::InvalidModule { .. })
        ));
    }

    assert!(Cause::new("ok_code", "new_group_2030").check().is_ok());
    assert!(Cause::new("ok_code", Group::OTHER).check().is_ok());
    assert!(matches!(
        Cause::new("ok_code", "").check(),
        Err(CauseError::InvalidGroup { .. })
    ));
    assert!(Cause::new("ok_code", "g\nx").check().is_err());
    assert!(Cause::new("ok_code", "g".repeat(65)).check().is_err());

    for ok_started in [Started::NO, Started::UNKNOWN, Started::YES] {
        assert!(base().with_started(ok_started).check().is_ok());
    }
    assert!(matches!(
        base().with_started("later").check(),
        Err(CauseError::InvalidStarted { .. })
    ));

    // At most 16 values, each with a valid name.
    let sixteen = (0..MAX_VALUES).fold(base(), |c, i| {
        c.with_value(format!("v{i}"), Value::count(i as u64))
    });
    assert!(sixteen.check().is_ok());
    let seventeen = sixteen.clone().with_value("v16", Value::count(1));
    assert_eq!(
        seventeen.check(),
        Err(CauseError::TooManyValues { count: 17 })
    );
    assert!(matches!(
        base().with_value("9bad", Value::count(1)).check(),
        Err(CauseError::InvalidValueName { .. })
    ));
    assert!(matches!(
        base().with_value("a".repeat(33), Value::count(1)).check(),
        Err(CauseError::InvalidValueName { .. })
    ));

    // Value content checks independent of list type.
    assert!(base().with_value("s", Value::choice("ok")).check().is_ok());
    assert!(base().with_value("s", Value::choice("")).check().is_err());
    assert!(base()
        .with_value("s", Value::name("x".repeat(400)))
        .check()
        .is_ok());
    assert!(base()
        .with_value("s", Value::name("x".repeat(401)))
        .check()
        .is_err());
    assert!(base()
        .with_value("s", Value::name("tab\there"))
        .check()
        .is_err());
    assert!(base().with_value("s", Value::thing("")).check().is_err());
    assert!(base()
        .with_value("s", Value::thing_named("id", "bad\nname"))
        .check()
        .is_err());
    assert!(base()
        .with_value("s", Value::money(1, "U\nSD"))
        .check()
        .is_err());
    assert!(base()
        .with_value("s", Value::money(MAX_SAFE_INTEGER, "USD"))
        .check()
        .is_ok());
    assert!(base()
        .with_value("s", Value::money(MAX_SAFE_INTEGER + 1, "USD"))
        .check()
        .is_err());
    assert!(base()
        .with_value("s", Value::count(MAX_SAFE_INTEGER + 1))
        .check()
        .is_err());
    assert!(base()
        .with_value("s", Value::names(["a"; 20], 20))
        .check()
        .is_ok());
    assert!(base()
        .with_value("s", Value::names(["a"; 21], 21))
        .check()
        .is_err());
    assert!(base()
        .with_value("s", Value::names(["a", "b"], 1))
        .check()
        .is_err());
    assert!(base()
        .with_value("s", Value::quote_from("text", "who\n"))
        .check()
        .is_err());
}

#[test]
fn cause_serialization_omits_absent_optionals_and_keeps_unknown_fields_ignored() {
    let cause = two_keys_cause();
    let value = cause.to_json_value();
    assert_eq!(
        value,
        json!({
            "code": "two_keys_stored",
            "group": "sign_in",
            "values": {"provider": {"id": "prov-1"}}
        })
    );
    let mut with_extra = value.clone();
    with_extra["brand_new_member"] = json!({"x": 1});
    let decoded: Cause = serde_json::from_value(with_extra).expect("ignores unknown members");
    assert_eq!(decoded, cause);
    assert_eq!(decoded.check(), Ok(()));

    // Group and Started are open on the wire: unknown strings decode cleanly.
    let open: Cause = serde_json::from_value(json!({
        "code": "c", "group": "future_group", "started": "future_started"
    }))
    .expect("open strings decode");
    assert_eq!(open.group.as_str(), "future_group");
    assert_eq!(open.group_for_reader(), "other");
    assert_eq!(
        open.started.map(|s| s.as_str().to_owned()),
        Some("future_started".to_owned())
    );
}

// ---------------------------------------------------------------------------
// allows checks against the list.
// ---------------------------------------------------------------------------

#[test]
fn allows_checks_group_module_and_retired() {
    let mut list = sample_list()
        .with_cause(CauseDefinition::new("retired_one", "settings", "Retired code.").retired());
    assert!(list.check().is_ok());

    assert!(list.allows(&two_keys_cause()).is_ok());
    assert!(list.allows(&two_keys_cause().with_module("insula")).is_ok());
    assert!(matches!(
        list.allows(&two_keys_cause().with_module("other-mod")),
        Err(AllowError::ModuleMismatch { .. })
    ));
    assert!(matches!(
        list.allows(&Cause::new("two_keys_stored", "limit")),
        Err(AllowError::GroupMismatch { .. })
    ));
    assert!(matches!(
        list.allows(&Cause::new("not_listed", "sign_in")),
        Err(AllowError::UnknownCode { .. })
    ));
    assert!(matches!(
        list.allows(&Cause::new("retired_one", "settings")),
        Err(AllowError::RetiredCode { .. })
    ));
    // Mutating a copy's owner/schema never affects `allows` code matching.
    list.owner = "other-owner".to_owned();
    assert!(matches!(
        list.allows(&two_keys_cause().with_module("insula")),
        Err(AllowError::ModuleMismatch { .. })
    ));
}

#[test]
fn allows_checks_value_types_and_choice_options() {
    let list = sample_list();

    // Wire form of `choice` is a plain string; options must match.
    assert!(list
        .allows(
            &Cause::new("mode_not_allowed", "input").with_value("mode", Value::choice("expired"))
        )
        .is_ok());
    // Built with `name` but wire form is string: still the same string form.
    assert!(list
        .allows(&Cause::new("mode_not_allowed", "input").with_value("mode", Value::name("revoked")))
        .is_ok());
    assert!(matches!(
        list.allows(
            &Cause::new("mode_not_allowed", "input").with_value("mode", Value::choice("other"))
        ),
        Err(AllowError::ChoiceNotInOptions { .. })
    ));
    assert!(matches!(
        list.allows(&Cause::new("mode_not_allowed", "input").with_value("mode", Value::count(1))),
        Err(AllowError::ValueTypeMismatch {
            expected: ValueType::Choice,
            ..
        })
    ));

    // Types stand in the list: a reader finds `name` in the list and a string on the wire.
    let parts = Cause::new("all_parts", "other")
        .with_value("part_name", Value::name("file.txt"))
        .with_value("part_names", Value::names(["a", "b"], 3))
        .with_value("said", Value::quote_from("quote text", "author"))
        .with_value("size", Value::size(500))
        .with_value("cost", Value::money(1_000_000, "EUR"))
        .with_value("at", Value::time(1_735_689_600_000))
        .with_value("took", Value::duration(20));
    assert_eq!(list.allows(&parts), Ok(()));

    // A reader that finds a value of another form than its list says treats it as unknown code.
    let wrong_forms = [
        parts.clone().with_value("part_name", Value::count(1)), // integer where name wanted
        parts
            .clone()
            .with_value("part_names", Value::name("not an object")), // string where names object wanted
        parts
            .clone()
            .with_value("said", Value::name("plain string")), // string where quote object wanted
        parts.clone().with_value("size", Value::name("500")), // string where size integer wanted
        parts.clone().with_value("cost", Value::count(12)),   // integer where money object wanted
        parts.clone().with_value("at", Value::thing("123")),  // object where time integer wanted
        parts.clone().with_value(
            "took",
            Value::Money {
                nanos: 1,
                currency: "USD".into(),
            },
        ), // money where duration integer wanted
    ];
    for wrong in wrong_forms {
        assert!(
            matches!(
                list.allows(&wrong),
                Err(AllowError::ValueTypeMismatch { .. })
            ),
            "wrong form must be refused: {wrong:?}"
        );
    }
}

#[test]
fn choices_refuse_a_word_outside_the_list_options() {
    let list = permissions_list(["see_calendar", "send_email"]);
    assert_eq!(list.check(), Ok(()));
    let cause = Cause::new("permissions_missing", Group::PERMISSION).with_value(
        "permissions",
        Value::choices(["see_calendar", "send_email"], 3),
    );
    assert_eq!(list.allows(&cause), Ok(()));

    let cause = cause.with_value(
        "permissions",
        Value::choices(["see_calendar", "read_mail"], 3),
    );
    assert_eq!(cause.check(), Ok(()));
    assert_eq!(
        list.allows(&cause),
        Err(AllowError::ChoiceNotInOptions {
            code: "permissions_missing".into(),
            value: "permissions".into(),
            found: "read_mail".into(),
        }),
    );
}

#[test]
fn choices_adding_an_option_breaks_list_compatibility() {
    let old = permissions_list(["see_calendar", "send_email"]);
    let reordered = permissions_list(["send_email", "see_calendar"]);
    let added = permissions_list(["see_calendar", "send_email", "read_mail"]);
    assert!(compatible(&old, &reordered).is_empty());
    assert!(matches!(
        compatible(&old, &added).as_slice(),
        [Problem::ChangedChoiceOptions { code, value, .. }]
            if code == "permissions_missing" && value == "permissions"
    ));
}

fn permissions_list<const N: usize>(options: [&str; N]) -> CauseList {
    CauseList::new("calendar-bridge").with_cause(
        CauseDefinition::new(
            "permissions_missing",
            Group::PERMISSION,
            "Grant the missing permissions to connect the calendar.",
        )
        .with_value(ValueSpec::choices("permissions", options)),
    )
}

#[test]
fn choices_old_style_reader_rejects_a_list_with_an_unknown_value_type() {
    let known = permissions_list(["see_calendar"]).to_json();
    assert!(CauseList::parse(&known).is_ok());
    // A reader that predates a value type refuses the entire list as invalid
    // JSON for this schema. It does not silently skip that declaration.
    let unknown = known.replace("\"type\": \"choices\"", "\"type\": \"future_choices\"");
    assert!(matches!(
        CauseList::parse(&unknown),
        Err(ListError::InvalidJson(message)) if message.contains("future_choices")
    ));
}

#[test]
fn allows_rejects_undeclared_values_and_bad_value_content() {
    let list = sample_list();
    assert!(matches!(
        list.allows(&two_keys_cause().with_value("undeclared", Value::count(1))),
        Err(AllowError::UndeclaredValue { .. })
    ));
    assert!(matches!(
        list.allows(&two_keys_cause().with_value("provider", Value::thing(""))),
        Err(AllowError::InvalidValue { .. })
    ));
    assert!(matches!(
        list.allows(&two_keys_cause().with_value("count", Value::count(MAX_SAFE_INTEGER + 1))),
        Err(AllowError::InvalidValue { .. })
    ));
    // A value kept as `Value::Other` by a lenient read is never accepted as valid.
    let parsed: Causes = serde_json::from_value(json!([{
        "code": "two_keys_stored",
        "group": "sign_in",
        "values": {"provider": {"id": "ok"}, "count": true}
    }]))
    .expect("lenient Cause deserialize");
    assert!(matches!(
        list.allows(&parsed[0]),
        Err(AllowError::ValueTypeMismatch {
            expected: ValueType::Count,
            ..
        })
    ));
}

#[test]
fn thing_values_and_unknown_of_work_on_wire_and_in_list() {
    let list = CauseList::new("sample-mod").with_cause(
        CauseDefinition::new("t_code", "other", "Has things. Pick one.")
            .with_value(ValueSpec::thing("named", ThingOf::MODEL))
            .with_value(ValueSpec::thing("plain", ThingOf::PROVIDER).optional())
            .with_value(ValueSpec::thing("future", "workspace").optional()),
    );
    assert_eq!(list.check(), Ok(()));
    let spec_of = list.causes[0]
        .values
        .iter()
        .find(|v| v.name == "future")
        .and_then(|v| v.of.as_ref())
        .expect("of present");
    assert!(!spec_of.known());

    // Unknown `of` allows both thing with name and without name.
    let cause = Cause::new("t_code", Group::OTHER)
        .with_value("named", Value::thing_named("m-1", "Model One"))
        .with_value("future", Value::thing("w-1"));
    assert_eq!(cause.check(), Ok(()));
    assert_eq!(list.allows(&cause), Ok(()));
}

// ---------------------------------------------------------------------------
// CauseList check, parse, to_json and builders.
// ---------------------------------------------------------------------------

#[test]
fn to_json_bytes_are_stable_pretty_and_newline_terminated() {
    let list = sample_list();
    let first = list.to_json();
    assert_eq!(first, list.to_json());
    assert!(first.starts_with(
        "{\n  \"schema\": \"cortexkit.causes/v1\",\n  \"owner\": \"insula\",\n  \"causes\": [\n"
    ));
    assert!(first.ends_with("\n}\n"));
    assert!(!first.ends_with("\n\n"));
    assert!(first.contains("\"type\": \"thing\""));
    assert!(!first.contains("\"value_type\""));
    assert!(!first
        .lines()
        .any(|line| line.ends_with(' ') || line.contains('\r')));

    let parsed = CauseList::parse(first.as_bytes()).expect("parse own to_json");
    assert_eq!(parsed.to_json(), first);
    assert_eq!(list.file_name(), "causes-insula.json");
}

#[test]
fn list_check_and_parse_enforce_contract_rules() {
    let mut list = sample_list();
    assert_eq!(list.check(), Ok(()));

    // Duplicate code in memory fails check() and parse(to_json()).
    list.causes.push(list.causes[0].clone());
    assert!(matches!(list.check(), Err(ListError::DuplicateCode { .. })));
    assert_eq!(
        CauseList::parse(list.to_json())
            .expect_err("duplicate refused")
            .kind(),
        "duplicate_code"
    );

    // Unsorted codes in a file fail parse even when each entry is valid,
    // while to_json() sorts them out.
    let mut unsorted = sample_list();
    unsorted.causes.swap(0, 1);
    assert_eq!(unsorted.check(), Ok(()));
    // Serialize unsorted Vec directly with serde_json (bypassing to_json sorting):
    let raw_unsorted = serde_json::to_string_pretty(&unsorted).expect("serde json");
    assert_eq!(
        CauseList::parse(&raw_unsorted)
            .expect_err("unsorted file refused")
            .kind(),
        "codes_not_sorted"
    );

    let mut bad_schema = sample_list();
    bad_schema.schema = "other/v1".into();
    let mut bad_owner = sample_list();
    bad_owner.owner = "bad_owner".into();

    let bad_cases = [
        (bad_schema, "schema_mismatch"),
        (bad_owner, "invalid_owner"),
        (
            CauseList::new("o").with_cause(CauseDefinition::new("7bad", "limit", "About.")),
            "invalid_code",
        ),
        (
            CauseList::new("o").with_cause(CauseDefinition::new("ok_code", "", "About.")),
            "invalid_group",
        ),
        (
            CauseList::new("o").with_cause(CauseDefinition::new(
                "ok_code",
                "limit",
                "Line one\nLine two",
            )),
            "invalid_about",
        ),
        (
            CauseList::new("o").with_cause(
                CauseDefinition::new("ok_code", "limit", "About.").with_values([
                    ValueSpec::new("x", ValueType::Count),
                    ValueSpec::new("x", ValueType::Count).optional(),
                ]),
            ),
            "duplicate_value_name",
        ),
        (
            CauseList::new("o").with_cause(
                CauseDefinition::new("ok_code", "limit", "About.")
                    .with_value(ValueSpec::new("t", ValueType::Thing)),
            ),
            "missing_thing_of",
        ),
        (
            CauseList::new("o").with_cause(
                CauseDefinition::new("ok_code", "limit", "About.")
                    .with_value(ValueSpec::new("c", ValueType::Choice)),
            ),
            "missing_choice_options",
        ),
        (
            CauseList::new("o").with_cause(
                CauseDefinition::new("ok_code", "limit", "About.")
                    .with_value(ValueSpec::thing("t", "provider").with_options(["a"])),
            ),
            "options_not_allowed",
        ),
        (
            CauseList::new("o").with_cause(
                CauseDefinition::new("ok_code", "limit", "About.")
                    .with_value(ValueSpec::new("t", ValueType::Name).with_of("provider")),
            ),
            "of_not_allowed",
        ),
    ];
    for (list, expected_kind) in bad_cases {
        assert_eq!(list.check().expect_err(expected_kind).kind(), expected_kind);
        assert_eq!(
            CauseList::parse(list.to_json())
                .expect_err(expected_kind)
                .kind(),
            expected_kind,
            "parse must refuse what check refuses ({expected_kind})"
        );
    }
}

#[test]
fn const_and_plain_builders_produce_identical_lists() {
    const CONST_LIST: StaticCauseList = StaticCauseList::new(
        "quota-reader",
        &[
            StaticCauseDefinition::new("b_code", "limit", "B happened. Do Y.").with_values(&[
                StaticValueSpec::choice("mode", &["a", "b"]),
                StaticValueSpec::thing("provider", "provider").optional(),
            ]),
            StaticCauseDefinition::new("a_code", "disk", "Disk full. Free space.").retired(),
        ],
    );
    let owned = CONST_LIST.to_list();
    let plain = CauseList::new("quota-reader")
        .with_cause(
            CauseDefinition::new("b_code", Group::LIMIT, "B happened. Do Y.")
                .with_value(ValueSpec::thing("provider", "provider").optional())
                .with_value(ValueSpec::choice("mode", ["a", "b"])),
        )
        .with_cause(
            CauseDefinition::new("a_code", "disk", "Disk full. Free space.").with_retired(true),
        );
    assert_eq!(owned.to_json(), plain.to_json());
    assert_eq!(CauseList::from(CONST_LIST).to_json(), plain.to_json());
    assert_eq!(
        CauseList::parse(plain.to_json()).expect("parse").to_json(),
        plain.to_json()
    );
}

// ---------------------------------------------------------------------------
// compatible between releases.
// ---------------------------------------------------------------------------

#[test]
fn compatible_allows_additions_optional_values_and_retiring() {
    let old = sample_list();
    assert!(old.check().is_ok());

    let mut clean_new = old.clone();
    clean_new.causes[0]
        .values
        .push(ValueSpec::new("extra", ValueType::Name).optional());
    clean_new.causes[1].retired = true;
    clean_new.causes[1].about = "Updated wording for writers and translators.".to_owned();
    clean_new.causes.push(CauseDefinition::new(
        "brand_new",
        "limit",
        "New thing. Do it.",
    ));
    assert_eq!(clean_new.check(), Ok(()));
    assert_eq!(compatible(&old, &clean_new), Vec::<Problem>::new());
    assert_eq!(compatible(&old, &old), Vec::<Problem>::new());
}

#[test]
fn compatible_rejects_each_breaking_change_kind() {
    let old = sample_list();

    let mut group_changed = old.clone();
    group_changed.causes[0].group = Group::from("limit");
    assert!(compatible(&old, &group_changed)
        .iter()
        .any(|p| p.kind() == "changed_group"));

    let mut value_removed = old.clone();
    value_removed.causes[0].values.pop(); // removes optional count
    assert!(compatible(&old, &value_removed)
        .iter()
        .any(|p| p.kind() == "removed_value"));

    fn provider_spec(l: &mut CauseList) -> &mut ValueSpec {
        l.causes[0]
            .values
            .iter_mut()
            .find(|v| v.name == "provider")
            .expect("provider spec")
    }

    let mut type_changed = old.clone();
    provider_spec(&mut type_changed).value_type = ValueType::Name;
    assert!(compatible(&old, &type_changed)
        .iter()
        .any(|p| p.kind() == "changed_value_type"));

    let mut of_changed = old.clone();
    provider_spec(&mut of_changed).of = Some(ThingOf::from("model"));
    assert!(compatible(&old, &of_changed)
        .iter()
        .any(|p| p.kind() == "changed_thing_of"));

    let mut opt_changed = old.clone();
    provider_spec(&mut opt_changed).optional = true;
    assert!(compatible(&old, &opt_changed)
        .iter()
        .any(|p| p.kind() == "changed_optional"));

    let mut req_added = old.clone();
    req_added.causes[0]
        .values
        .push(ValueSpec::new("extra", ValueType::Size));
    assert!(compatible(&old, &req_added)
        .iter()
        .any(|p| p.kind() == "added_required_value"));

    let mut opts_changed = old.clone();
    opts_changed.causes[1].values[0].options = Some(vec!["expired".to_owned()]);
    assert!(compatible(&old, &opts_changed)
        .iter()
        .any(|p| p.kind() == "changed_choice_options"));

    let mut unretired = old.clone();
    unretired.causes[0].retired = true;
    let mut unretired_new = unretired.clone();
    unretired_new.causes[0].retired = false;
    assert!(compatible(&unretired, &unretired_new)
        .iter()
        .any(|p| p.kind() == "unretired_code"));

    // Removing an already-retired code is still a removal.
    let mut retired_old = old.clone();
    retired_old.causes[0].retired = true;
    let retired_new = replace_list_without(&retired_old, "two_keys_stored");
    assert!(compatible(&retired_old, &retired_new)
        .iter()
        .any(|p| p.kind() == "removed_code"));

    let other_owner = CauseList::new("someone-else");
    let probs = compatible(&old, &other_owner);
    assert_eq!(probs.len(), 1);
    assert_eq!(probs[0].kind(), "owner_changed");
}

fn replace_list_without(list: &CauseList, code: &str) -> CauseList {
    let mut copy = list.clone();
    copy.causes.retain(|c| c.code != code);
    copy
}

// ---------------------------------------------------------------------------
// Never panics on hostile input.
// ---------------------------------------------------------------------------

#[test]
fn hostile_inputs_never_panic() {
    let nasty = [
        json!(null),
        json!(true),
        json!(false),
        json!(-9_223_372_036_854_775_808i64),
        json!(u64::MAX),
        json!(f64::MAX),
        json!(-1.25),
        json!(""),
        json!("🦀\u{0}\n\r\t\u{2028}\u{2029}é中".repeat(500)),
        json!([[[[null]]]]),
        json!({"code": {"deep": [1, {"x": "y"}]}, "group": ["limit"]}),
        json!({"causes": "limit", "cause": [1, 2]}),
        json!({"causes": [{"code": "a".repeat(10_000), "group": "g".repeat(10_000)}]}),
        json!({"code": "ok_code", "group": "g", "values": {"x": {"id": "a", "names": [], "total": 1}}}),
    ];
    let list = sample_list();
    for item in &nasty {
        let _ = Causes::from_detail(item);
        let _ = Causes::from_object(item);
        let _ = Value::from_json(item);
        let _ = serde_json::from_value::<Cause>(item.clone());
        let _ = serde_json::from_value::<Causes>(item.clone());
        if let Ok(c) = serde_json::from_value::<Cause>(item.clone()) {
            let _ = c.check();
            let _ = list.allows(&c);
        }
        for text in [item.to_string(), "{".to_owned(), "\u{0}".to_owned()] {
            let _ = CauseList::parse(text);
        }
        let _ = CauseList::parse([0xff, 0xfe, 0xfd, b'{']);
    }
    // Deeply nested JSON within parser recursion limits, and invalid UTF-8 bytes.
    let deep = format!("{}\"a\"{}", "[".repeat(120), "]".repeat(120));
    let _ = CauseList::parse(&deep);
    if let Ok(value) = serde_json::from_str::<JsonValue>(&deep) {
        let _ = Causes::from_detail(&value);
    }
}
