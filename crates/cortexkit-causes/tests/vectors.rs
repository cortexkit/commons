//! Tests that read the repository's `test-vectors/causes-v1` samples.
//!
//! Gated by `test-vectors` like `cortexkit-doctor`'s root vector tests, so the
//! packaged crate's default tests never depend on a checkout above it.

use cortexkit_causes::{
    compatible, AllowError, Cause, CauseDefinition, CauseList, Causes, Group, ListError, Problem,
    Started, StaticCauseDefinition, StaticCauseList, StaticValueSpec, ThingOf, Value, ValueSpec,
    ValueType, SCHEMA,
};
use serde_json::{json, Value as JsonValue};
use std::path::PathBuf;

fn vector_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("test-vectors")
        .join("causes-v1")
}

fn read_bytes(name: &str) -> Vec<u8> {
    std::fs::read(vector_dir().join(name)).unwrap_or_else(|e| panic!("read vector {name}: {e}"))
}

fn read_text(name: &str) -> String {
    String::from_utf8(read_bytes(name)).unwrap_or_else(|e| panic!("utf8 {name}: {e}"))
}

fn read_json(name: &str) -> JsonValue {
    serde_json::from_str(&read_text(name)).unwrap_or_else(|e| panic!("json {name}: {e}"))
}

fn insula_list() -> CauseList {
    CauseList::parse(read_bytes("list.json")).expect("list.json parses")
}

#[test]
fn vector_sha256sums_cover_every_file_and_readme_documents_every_file() {
    let dir = vector_dir();
    let mut on_disk = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("vector dir exists") {
        let path = entry.expect("dir entry").path();
        assert!(path.is_file(), "no subdirectories in vectors: {path:?}");
        let name = path
            .file_name()
            .expect("file name")
            .to_str()
            .expect("utf8 name")
            .to_owned();
        assert!(
            name.len() < 100 && !name.contains(' '),
            "simple file name: {name}"
        );
        if name != "SHA256SUMS" {
            on_disk.push(name);
        }
    }
    on_disk.sort();
    let mut byte_sorted = on_disk.clone();
    byte_sorted.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    assert_eq!(on_disk, byte_sorted, "ASCII sorted file names");

    let sums = read_text("SHA256SUMS");
    assert!(sums.ends_with('\n') && !sums.contains('\r'));
    let lines: Vec<&str> = sums.lines().collect();
    assert_eq!(
        lines.len(),
        on_disk.len(),
        "SHA256SUMS lists every file once"
    );
    for (line, name) in lines.iter().zip(&on_disk) {
        let (hash, listed_name) = line.split_once("  ").expect("two spaces separator");
        assert_eq!(listed_name, name);
        assert_eq!(hash.len(), 64);
        assert!(hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    }

    // README names every sample file.
    let readme = read_text("README.md");
    for name in &on_disk {
        assert!(
            readme.contains(name.as_str()),
            "README must describe {name}"
        );
    }
    assert!(readme.contains("SHA256SUMS"));
}

#[test]
fn vector_error_one_cause_reads_and_round_trips() {
    let v = read_json("error-one-cause.json");
    assert_eq!(v["code"], "quota_read_failed");
    assert!(v["message"].as_str().is_some_and(|m| !m.is_empty()));
    let detail = &v["detail"];
    let causes = Causes::from_detail(detail).expect("one cause read");
    assert_eq!(causes.len(), 1);
    assert_eq!(causes[0].code, "two_keys_stored");
    assert_eq!(causes[0].group.as_str(), Group::SIGN_IN);
    assert_eq!(
        causes[0].module, None,
        "absent module means program that answers"
    );
    assert!(causes.check().is_ok());

    let list = insula_list();
    assert_eq!(list.allows(&causes[0]), Ok(()));

    // Round-trip preserves request_id, outer code and message, and replaces nothing else.
    let written = causes.add_to_detail(Some(detail.clone()));
    assert_eq!(written, *detail);
    assert_eq!(Causes::from_detail(&written), Some(causes.clone()));

    // Also matches an entry built directly from Rust builders.
    let built = Cause::new("two_keys_stored", Group::SIGN_IN)
        .with_value("provider", Value::thing_named("prov-main", "Main provider"))
        .with_value("count", Value::count(2));
    assert_eq!(built, causes[0]);
}

#[test]
fn vector_passed_on_error_matches_pass_on_helper() {
    let v = read_json("passed-on-error.json");
    let causes = Causes::from_detail(&v["detail"]).expect("two causes");
    assert_eq!(causes.len(), 2);
    assert_eq!(causes[0].code, "five_hour_limit_reached");
    assert_eq!(causes[0].module, None);
    assert_eq!(causes[1].code, "two_keys_stored");
    assert_eq!(causes[1].module.as_deref(), Some("origin-vault"));

    // Reconstruct what the origin itself sent (its own module was absent).
    let mut origin_detail = v["detail"].clone();
    origin_detail["causes"] = json!([origin_cause_without_module(&v["detail"]["causes"][1])]);
    let origin_causes = Causes::from_detail(&origin_detail).expect("origin list");

    let combined = origin_causes.passed_on(causes[0].clone(), "origin-vault");
    assert_eq!(combined, causes, "passed_on reproduces passed-on vector");
    assert_eq!(
        combined.add_to_detail(Some(v["detail"].clone())),
        v["detail"],
        "add_to_detail reproduces vector detail"
    );

    // Outer `code` and `message` of a passed-on error are unchanged by causes.
    let list = insula_list();
    assert_eq!(list.allows(&causes[0]), Ok(()));
    assert!(matches!(
        list.allows(&causes[1]),
        Err(AllowError::ModuleMismatch { ref found, .. }) if found == "origin-vault"
    ));
}

fn origin_cause_without_module(entry: &JsonValue) -> JsonValue {
    let mut copy = entry.clone();
    if let Some(map) = copy.as_object_mut() {
        map.remove("module");
    }
    copy
}

#[test]
fn vector_health_report_and_row_read_beside_state_and_summary() {
    let health = read_json("health-report.json");
    assert!(health.get("summary").is_some());
    let health_causes = Causes::from_object(&health).expect("health causes");
    assert_eq!(health_causes.len(), 2);
    assert_eq!(health_causes.add_to_object(Some(health.clone())), health);
    // Most important first; a reader shows at least the first.
    assert_eq!(health_causes.first().code, "two_keys_stored");

    let row = read_json("row.json");
    assert_eq!(row["state"], "failed");
    let row_causes = Causes::from_object(&row).expect("row causes");
    assert_eq!(row_causes.len(), 1);
    assert_eq!(row_causes.add_to_object(Some(row.clone())), row);
    // A row's `causes` sits beside state, not inside `detail` of an error envelope.
    assert_eq!(Causes::from_detail(&json!({"detail": row})), None);
    assert_eq!(Causes::from_object(&json!({"detail": row})), None);
}

#[test]
fn vector_health_ok_information_reads_beside_summary() {
    let health = read_json("health-ok-information.json");
    assert_eq!(health["status"], "ok");
    assert_eq!(health["summary"], "Standing by: Rowan watches Seedbox.");
    let causes = Causes::from_object(&health).expect("informational cause");
    assert_eq!(causes.len(), 1);
    let cause = causes.first();
    assert_eq!(cause.code, "watch_standing_by");
    assert_eq!(cause.check(), Ok(()));
    assert_eq!(causes.add_to_object(Some(health.clone())), health);
}

#[test]
fn vector_values_cover_all_types_and_thing_variants() {
    let v = read_json("values.json");
    let list = CauseList::parse(v["list"].to_string()).expect("values list parses");
    assert_eq!(list.check(), Ok(()));
    assert_eq!(list.owner, "sample-mod");

    let all_kinds = list
        .causes
        .iter()
        .find(|c| c.code == "all_kinds")
        .expect("all_kinds defined");
    assert_eq!(all_kinds.values.len(), ValueType::ALL.len());
    for ty in ValueType::ALL {
        assert!(
            all_kinds.values.iter().any(|spec| spec.value_type == *ty),
            "list must declare type {ty}"
        );
    }

    // The Rust builders produce the exact wire values in the sample.
    let built_values = [
        ("thing", Value::thing("comp-7")),
        ("name", Value::name("settings.json")),
        ("names", Value::names(["alpha", "beta"], 5)),
        ("quote", Value::quote_from("device is busy", "daemon")),
        ("choice", Value::choice("expired")),
        ("choices", Value::choices(["see_calendar", "send_email"], 3)),
        ("count", Value::count(3)),
        ("size", Value::size(2048)),
        ("money", Value::money(12_500_000_000, "USD")),
        ("time", Value::time(1_735_689_600_000)),
        ("duration", Value::duration(1500)),
    ];
    let mut built_cause = Cause::new("all_kinds", Group::OTHER);
    for (name, value) in built_values {
        assert_eq!(
            value.to_json(),
            v["entries"]["every_value_type"]["values"][name],
            "builder wire form for {name}"
        );
        built_cause = built_cause.with_value(name, value);
    }
    assert_eq!(built_cause.check(), Ok(()));
    assert_eq!(list.allows(&built_cause), Ok(()));
    assert_eq!(
        built_cause.to_json_value(),
        v["entries"]["every_value_type"],
        "built cause equals vector entry"
    );

    // Check every entry in `entries` through the lenient reader and `allows`.
    for (key, expected) in v["entries"].as_object().expect("entries object") {
        let detail = json!({"causes": [expected.clone()]});
        let causes = Causes::from_detail(&detail).expect("entry read leniently");
        assert_eq!(causes.len(), 1, "{key}");
        assert_eq!(causes[0].check(), Ok(()), "{key}");
        assert_eq!(list.allows(&causes[0]), Ok(()), "{key}");
    }

    // Explicit thing variants from the samples.
    let with_name = Causes::from_detail(&json!({"causes": [v["entries"]["thing_with_name"]]}))
        .expect("with name");
    let without_name =
        Causes::from_detail(&json!({"causes": [v["entries"]["thing_without_name"]]}))
            .expect("without name");
    let unknown_of = Causes::from_detail(&json!({"causes": [v["entries"]["thing_unknown_of"]]}))
        .expect("unknown of");
    assert_eq!(
        with_name[0].values["target"],
        Value::thing_named("model-xyz", "Model Xyz")
    );
    assert_eq!(
        without_name[0].values["target"],
        Value::thing("provider-abc")
    );
    assert_eq!(
        unknown_of[0].values["target"],
        Value::thing_named("ws-7", "Studio")
    );

    // An unnamed value on the unknown `of` kind also passes list checks.
    let unnamed_on_unknown_of =
        Cause::new("thing_unknown_of", "other").with_value("target", Value::thing("ws-99"));
    assert_eq!(list.allows(&unnamed_on_unknown_of), Ok(()));
}

#[test]
fn vector_unknown_code_with_known_group() {
    let v = read_json("unknown-code.json");
    let causes = Causes::from_detail(&v["detail"]).expect("entry kept");
    assert_eq!(causes.len(), 1);
    let cause = &causes[0];
    assert_eq!(cause.code, "brand_new_quota_rule");
    assert!(cause.group.known());
    assert_eq!(cause.group.for_reader(), "limit");
    assert_eq!(cause.group_for_reader(), "limit");

    // Reader's list (insula's list) doesn't have this code: allows says UnknownCode,
    // so the reader falls back to the group's general sentence (limit).
    let list = insula_list();
    assert_eq!(
        list.allows(cause),
        Err(AllowError::UnknownCode {
            code: cause.code.clone()
        })
    );
}

#[test]
fn vector_unknown_group_kept_and_reported_as_other() {
    let v = read_json("unknown-group.json");
    let causes = Causes::from_detail(&v["detail"]).expect("entry kept");
    assert_eq!(causes.len(), 1);
    let cause = &causes[0];
    assert_eq!(cause.group.as_str(), "future_group");
    assert!(!cause.group.known());
    assert_eq!(cause.group.for_reader(), "other");
    assert_eq!(cause.group_for_reader(), "other");
    assert_eq!(
        cause.check(),
        Ok(()),
        "open groups are valid for strict check"
    );

    // What is written back still carries `future_group`, not `other`.
    let written = causes.add_to_detail(Some(v["detail"].clone()));
    assert_eq!(written, v["detail"]);
}

#[test]
fn vector_skipped_entries_and_none_cases() {
    let v = read_json("skipped-entries.json");
    let causes = Causes::from_detail(&v["detail"]).expect("some entries survive");
    let codes: Vec<&str> = causes.iter().map(|c| c.code.as_str()).collect();
    let expected: Vec<&str> = v["kept_codes"]
        .as_array()
        .expect("kept_codes array")
        .iter()
        .map(|c| c.as_str().expect("code str"))
        .collect();
    assert_eq!(
        codes, expected,
        "exactly the valid-code, valid-group entries survive"
    );

    // `second_valid` keeps its values, unknown started and module as it came.
    let second = causes
        .iter()
        .find(|c| c.code == "second_valid")
        .expect("second_valid kept");
    assert_eq!(second.module.as_deref(), Some("other-mod"));
    assert_eq!(
        second.started.as_ref().map(Started::as_str),
        Some("later_value")
    );
    assert_eq!(second.values["count"].to_json(), json!(-1));
    assert_eq!(second.values["odd"].to_json(), json!(null));
    assert_eq!(second.values["s"].to_json(), json!(""));
    assert!(
        second.check().is_err(),
        "strict check refuses what lenient read kept"
    );

    // Unknown members on skipped and kept entries don't disturb anything; round-trip JSON keeps entries.
    let round = causes.add_to_detail(Some(v["detail"].clone()));
    assert_eq!(round["note"], "mixed entries");
    let round_causes = Causes::from_detail(&round).expect("re-read");
    assert_eq!(round_causes, causes);

    for (name, detail) in v["none_details"].as_object().expect("none_details object") {
        assert_eq!(
            Causes::from_detail(detail),
            None,
            "none_details case {name}"
        );
    }
}

#[test]
fn vector_list_json_is_canonical_to_json_output() {
    let bytes = read_bytes("list.json");
    let text = String::from_utf8(bytes.clone()).expect("utf8 list.json");
    assert!(text.ends_with('\n') && !text.ends_with("\n\n"));

    let parsed = CauseList::parse(&bytes).expect("parse list.json");
    assert_eq!(parsed.check(), Ok(()));
    assert_eq!(parsed.schema, SCHEMA);
    assert_eq!(parsed.owner, "insula");
    assert_eq!(
        parsed.to_json(),
        text,
        "parsed list serializes to exact file bytes"
    );
    assert_eq!(parsed.file_name(), "causes-insula.json");

    // Rebuild with plain function builder (deliberately shuffled insertion order)
    // and with the const StaticCauseList builder: both must give the same bytes.
    let built = CauseList::new("insula")
        .with_cause(
            CauseDefinition::new(
                "two_keys_stored",
                Group::SIGN_IN,
                "Two keys are saved for one provider, and only one can be read. Remove one of them.",
            )
            .with_value(ValueSpec::thing("provider", "provider"))
            .with_value(ValueSpec::new("count", ValueType::Count).optional()),
        )
        .with_cause(
            CauseDefinition::new("mode_not_allowed", Group::INPUT, "This mode cannot be used here. Choose one of the listed modes.")
                .with_value(ValueSpec::choice("mode", ["auto", "manual", "off"])),
        )
        .with_cause(
            CauseDefinition::new("five_hour_limit_reached", Group::LIMIT, "The plan's five hours are over. Wait for the reset or change plan.")
                .with_value(ValueSpec::new("reset_at", ValueType::Time).optional())
                .with_value(ValueSpec::thing("provider", "provider")),
        )
        .with_cause(
            CauseDefinition::new("old_setup_step", Group::SETTINGS, "This setup step is no longer used.").retired(),
        )
        .with_cause(
            CauseDefinition::new("permissions_missing", Group::PERMISSION, "The plugin lacks permissions. Grant them to connect it.")
                .with_value(ValueSpec::choices("permissions", ["see_calendar", "send_email", "read_contacts"]))
                .with_value(ValueSpec::thing("plugin", ThingOf::PLUGIN)),
        );
    assert_eq!(built.to_json(), text);

    const CONST_LIST: StaticCauseList = StaticCauseList::new(
        "insula",
        &[
            StaticCauseDefinition::new("five_hour_limit_reached", "limit", "The plan's five hours are over. Wait for the reset or change plan.")
                .with_values(&[
                    StaticValueSpec::thing("provider", "provider"),
                    StaticValueSpec::new("reset_at", ValueType::Time).optional(),
                ]),
            StaticCauseDefinition::new("mode_not_allowed", "input", "This mode cannot be used here. Choose one of the listed modes.")
                .with_values(&[StaticValueSpec::choice("mode", &["auto", "manual", "off"])]),
            StaticCauseDefinition::new("old_setup_step", "settings", "This setup step is no longer used.").retired(),
            StaticCauseDefinition::new("permissions_missing", "permission", "The plugin lacks permissions. Grant them to connect it.")
                .with_values(&[
                    StaticValueSpec {
                        options: Some(&["see_calendar", "send_email", "read_contacts"]),
                        ..StaticValueSpec::new("permissions", ValueType::Choices)
                    },
                    StaticValueSpec::thing("plugin", ThingOf::PLUGIN),
                ]),
            StaticCauseDefinition::new("two_keys_stored", "sign_in", "Two keys are saved for one provider, and only one can be read. Remove one of them.")
                .with_values(&[
                    StaticValueSpec::thing("provider", "provider"),
                    StaticValueSpec::new("count", ValueType::Count).optional(),
                ]),
        ],
    );
    assert_eq!(CONST_LIST.to_list().to_json(), text);

    // Every non-retired code accepts a matching cause and refuses mismatches.
    for entry in parsed.causes.iter().filter(|c| !c.retired) {
        let mut cause = Cause::new(&entry.code, entry.group.clone());
        for spec in &entry.values {
            if spec.optional {
                continue;
            }
            let sample_value = match spec.value_type {
                ValueType::Thing => Value::thing("prov-sample"),
                ValueType::Name => Value::name("a name"),
                ValueType::Names => Value::names(["a"], 1),
                ValueType::Quote => Value::quote("quoted"),
                ValueType::Choice => {
                    Value::choice(spec.options.as_ref().expect("options")[0].clone())
                }
                ValueType::Choices => Value::choices(
                    spec.options.as_ref().expect("options")[..2].iter().cloned(),
                    3,
                ),
                ValueType::Count | ValueType::Size | ValueType::Time | ValueType::Duration => {
                    Value::count(1)
                }
                ValueType::Money => Value::money(1, "USD"),
                _ => Value::count(1),
            };
            cause = cause.with_value(&spec.name, sample_value);
        }
        assert_eq!(cause.check(), Ok(()), "{}", entry.code);
        assert_eq!(parsed.allows(&cause), Ok(()), "{}", entry.code);
    }
}

#[test]
fn vector_refused_lists_are_refused_for_stated_reason() {
    let v = read_json("refused-lists.json");
    let cases = v["cases"].as_array().expect("cases array");
    assert!(cases.len() >= 15);
    let mut seen_kinds = std::collections::BTreeSet::new();
    for case in cases {
        let name = case["name"].as_str().expect("name");
        let expected_kind = case["error"].as_str().expect("error kind");
        assert!(
            case["why"].as_str().is_some_and(|s| !s.is_empty()),
            "{name} needs why"
        );
        seen_kinds.insert(expected_kind.to_owned());

        let serialized = serde_json::to_vec(&case["list"]).expect("to vec");
        let parse_err = CauseList::parse(&serialized).expect_err("refused by parse");
        assert_eq!(parse_err.kind(), expected_kind, "case {name}: {parse_err}");
        let parse_text_err =
            CauseList::parse(case["list"].to_string()).expect_err("refused by parse str");
        assert_eq!(parse_text_err.kind(), expected_kind, "case {name}");

        // If the JSON also deserializes into CauseList, check() agrees on content
        // (sorted order in a file is `parse`'s rule, not in-memory `check`'s).
        if let Ok(decoded) = serde_json::from_value::<CauseList>(case["list"].clone()) {
            if expected_kind == "codes_not_sorted" {
                assert_eq!(decoded.check(), Ok(()), "case {name}");
                assert_eq!(
                    CauseList::parse(decoded.to_json())
                        .expect("to_json sorts")
                        .to_json(),
                    decoded.to_json()
                );
            } else {
                assert_eq!(
                    decoded.check().expect_err("check refuses").kind(),
                    expected_kind,
                    "case {name}"
                );
            }
        } else {
            assert_eq!(
                expected_kind, "invalid_json",
                "serde refusal only expected for shape errors: {name}"
            );
        }
    }

    // Every non-JSON/shape ListError kind appears in the vector set.
    for kind in [
        "schema_mismatch",
        "invalid_owner",
        "codes_not_sorted",
        "duplicate_code",
        "invalid_code",
        "invalid_group",
        "invalid_about",
        "too_many_values",
        "invalid_value_name",
        "duplicate_value_name",
        "missing_thing_of",
        "invalid_thing_of",
        "of_not_allowed",
        "missing_choice_options",
        "invalid_choice_option",
        "duplicate_choice_option",
        "options_not_allowed",
    ] {
        assert!(
            seen_kinds.contains(kind),
            "missing refused-list kind {kind}"
        );
    }

    for text in v["invalid_json_texts"]
        .as_array()
        .expect("invalid_json_texts")
    {
        let text = text.as_str().expect("string");
        let err: ListError = CauseList::parse(text).expect_err("must refuse invalid json");
        assert_eq!(err.kind(), "invalid_json", "{text:?}");
    }
}

#[test]
fn vector_incompatible_lists_report_expected_problems_and_allow_additions() {
    let v = read_json("incompatible-lists.json");
    for case in v["incompatible"].as_array().expect("incompatible array") {
        let name = case["name"].as_str().expect("name");
        let old = CauseList::parse(case["old"].to_string()).expect("old parses");
        let new = CauseList::parse(case["new"].to_string()).expect("new parses");
        assert_eq!(old.check(), Ok(()), "{name} old valid");
        assert_eq!(new.check(), Ok(()), "{name} new valid");
        let expected_kind = case["problem"].as_str().expect("problem kind");
        let problems: Vec<Problem> = compatible(&old, &new);
        assert!(!problems.is_empty(), "{name} must not be compatible");
        assert!(
            problems.iter().any(|p| p.kind() == expected_kind),
            "{name} expected problem {expected_kind}, got {problems:?}"
        );
    }

    for case in v["compatible"].as_array().expect("compatible array") {
        let name = case["name"].as_str().expect("name");
        let old = CauseList::parse(case["old"].to_string()).expect("old parses");
        let new = CauseList::parse(case["new"].to_string()).expect("new parses");
        assert_eq!(old.check(), Ok(()), "{name} old valid");
        assert_eq!(new.check(), Ok(()), "{name} new valid");
        assert_eq!(
            compatible(&old, &new),
            Vec::<Problem>::new(),
            "{name} must be compatible"
        );
    }
}

#[test]
fn vector_types_and_groups_match_public_constants() {
    // Small smoke check that public constants used in the README and samples exist.
    assert_eq!(Group::SIGN_IN, "sign_in");
    assert_eq!(ThingOf::PROVIDER, "provider");
    assert_eq!(SCHEMA, "cortexkit.causes/v1");
}
