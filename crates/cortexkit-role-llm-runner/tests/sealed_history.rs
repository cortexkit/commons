use cortexkit_role_llm_runner as runner;
use runner::describe::{check_describe, DescribeProblem};
use runner::errors::{self, SealedHistoryRefusal};
use runner::harness_move::{Compaction, Decoder, Encoder, ErrorReason, Header};
use runner::history::{HistoryPage, HistoryRequest};
use runner::read::{HeadMeta, ReadPage, ReadRequest, TagReadAnswer};
use runner::sealed::*;
use runner::vectors::sealed_history::{DIR, FILES, SHA256SUMS};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn sample(name: &str) -> &'static str {
    FILES
        .iter()
        .find(|(file, _)| *file == name)
        .unwrap_or_else(|| panic!("missing sample {name}"))
        .1
}

fn round_trip<T: DeserializeOwned + Serialize>(name: &str) -> T {
    let bytes = sample(name);
    let value: T = serde_json::from_str(bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(
        format!("{}\n", serde_json::to_string(&value).unwrap()),
        bytes,
        "{name}"
    );
    value
}

#[test]
fn sealed_history_sample_checksums() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("test-vectors")
        .join(DIR);
    let mut names: Vec<_> = std::fs::read_dir(directory)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.retain(|name| name != "SHA256SUMS");
    names.sort();
    assert_eq!(
        names,
        FILES.iter().map(|(name, _)| *name).collect::<Vec<_>>()
    );
    let computed: String = FILES
        .iter()
        .map(|(name, contents)| format!("{:x}  {name}\n", Sha256::digest(contents)))
        .collect();
    assert_eq!(computed, SHA256SUMS);
}

fn describe(member: Value) -> Value {
    let group = runner::capabilities::SEALED_HISTORY;
    let mut ops = runner::REQUIRED_OPS.to_vec();
    ops.extend_from_slice(runner::capabilities::group_ops(group).unwrap());
    json!({
        "majors": [{"version": runner::PROVIDES, "ops": ops, "stability": "alpha"}],
        "implementation_version": "test",
        "capabilities": [group],
        "session_capabilities_from": "baseline",
        "sealed_history": member,
    })
}

#[test]
fn sealed_history_describe_checks_declaration_and_stores() {
    let member = round_trip::<SealedHistory>("describe-member.json");
    let raw = describe(json!(&member));
    assert_eq!(check_describe(&raw).unwrap().sealed_history, Some(member));
    for (field, value, problem) in [
        ("capabilities", json!([]), "sealed_history_undeclared"),
        ("sealed_history", Value::Null, "sealed_history_missing"),
        (
            "sealed_history",
            json!({"store":"maple", "reads":17}),
            "invalid_sealed_history",
        ),
    ] {
        let mut bad = raw.clone();
        bad[field] = value;
        let problems = check_describe(&bad).unwrap_err();
        assert!(problems.iter().any(|e| matches!(e, DescribeProblem::Undecodable(name) if name.split(':').next() == Some(problem))), "{problems:?}");
    }
    for (store, reads, expected) in [
        ("Maple", vec!["Maple"], "invalid store name"),
        ("maple", vec![], "reads must contain 1 to 16 names"),
        (
            "maple",
            vec!["maple", "maple"],
            "duplicate store name at reads[1]",
        ),
        (
            "maple",
            vec!["maple", "cedar_id"],
            "invalid store name at reads[1]",
        ),
        ("maple", vec!["cedar"], "reads does not include store"),
    ] {
        let bad = describe(json!({"store":store, "reads":reads}));
        assert!(check_describe(&bad)
            .unwrap_err()
            .contains(&DescribeProblem::Undecodable(format!(
                "invalid_sealed_history: {expected}"
            ))));
    }
    let mut future = raw.clone();
    future["sealed_history"]["new_field"] = json!(17);
    assert!(check_describe(&future).is_ok());
    let mut missing_op = raw;
    missing_op["majors"][0]["ops"]
        .as_array_mut()
        .unwrap()
        .retain(|op| op != runner::ops::SEALED_HISTORY_RELEASE_PART);
    assert!(check_describe(&missing_op)
        .unwrap_err()
        .contains(&DescribeProblem::GroupIncomplete {
            capability: runner::capabilities::SEALED_HISTORY,
            op: runner::ops::SEALED_HISTORY_RELEASE_PART,
        }));
}

fn formats(value: Value) -> Formats {
    serde_json::from_value(value).unwrap()
}

#[test]
fn sealed_history_describe_formats_cover_exactly_the_readable_stores() {
    let member = round_trip::<SealedHistory>("describe-member-formats.json");
    let raw = describe(json!(&member));
    assert_eq!(check_describe(&raw).unwrap().sealed_history, Some(member));

    let names = |count: usize| (0..count).map(|i| format!("n{i}")).collect::<Vec<_>>();
    for good in [
        json!(names(512)),
        json!(["a"]),
        json!([format!("a{}", "z".repeat(63))]),
        json!(["z9./-"]),
    ] {
        let mut raw = raw.clone();
        raw["sealed_history"]["formats"]["maple"] = good.clone();
        assert!(check_describe(&raw).is_ok(), "{good}");
    }
    let ok = json!(["row/v1"]);
    for bad in [
        json!(null),
        json!([]),
        json!({}),
        json!({"maple": ok}),
        json!({"maple": ok, "cedar": ok, "birch": ok}),
        json!({"maple": ok, "cedar": ok, "Birch": ok}),
        json!({"maple": ok, "cedar": null}),
        json!({"maple": ok, "cedar": "row/v1"}),
        json!({"maple": ok, "cedar": [7]}),
        json!({"maple": ok, "cedar": []}),
        json!({"maple": ok, "cedar": names(513)}),
        json!({"maple": ok, "cedar": ["row/v1", "tool/v1", "row/v1"]}),
        json!({"maple": ok, "cedar": [""]}),
        json!({"maple": ok, "cedar": ["Row/v1"]}),
        json!({"maple": ok, "cedar": ["1row"]}),
        json!({"maple": ok, "cedar": ["/row"]}),
        json!({"maple": ok, "cedar": ["row_v1"]}),
        json!({"maple": ok, "cedar": ["row v1"]}),
        json!({"maple": ok, "cedar": ["rów"]}),
        json!({"maple": ok, "cedar": [format!("a{}", "z".repeat(64))]}),
    ] {
        let mut raw = raw.clone();
        raw["sealed_history"]["formats"] = bad.clone();
        let problems = check_describe(&raw).unwrap_err();
        assert!(
            matches!(&problems[..], [DescribeProblem::Undecodable(text)]
                if text.starts_with("invalid_sealed_history: ")),
            "{bad}: {problems:?}"
        );
    }
}

#[test]
fn sealed_history_head_and_freeze_formats_have_the_same_form() {
    let head = round_trip::<HeadMeta>("head-sealed-formats.json");
    assert!(head.snapshot_consistent());
    let needed = head.sealed_formats.clone().unwrap();
    let frozen = round_trip::<FreezeAnswer>("freeze-formats.json")
        .sealed
        .unwrap();
    assert_eq!(frozen.formats.as_ref(), Some(&needed));
    assert_eq!(check_formats(&needed), Ok(()));
    let readable = round_trip::<SealedHistory>("describe-member-formats.json").formats;
    assert_eq!(missing_format(Some(&needed), readable.as_ref()), Ok(()));
    assert_eq!(
        head,
        head.clone().with_sealed_formats(needed.clone()),
        "the setter fills the same member"
    );
    assert_eq!(
        FreezeSealedAnswer::new(frozen.parts.clone(), frozen.fits).with_formats(needed),
        frozen
    );

    for bad in [
        json!({}),
        json!({"Maple": ["row/v1"]}),
        json!({"maple": []}),
        json!({"maple": ["row/v1", "row/v1"]}),
        json!({"maple": ["row v1"]}),
    ] {
        assert!(check_formats(&formats(bad.clone())).is_err(), "{bad}");
        // It stops the move, and the head stays usable for everything else.
        let head = head.clone().with_sealed_formats(formats(bad.clone()));
        assert!(head.snapshot_consistent(), "{bad}");
        assert_eq!(
            missing_format(head.sealed_formats.as_ref(), readable.as_ref()),
            Err(MissingFormat::NeededUnknown),
            "{bad}"
        );
    }
    for (name, path) in [
        ("head-sealed-formats.json", "/sealed_formats"),
        ("freeze-formats.json", "/sealed/formats"),
    ] {
        let mut raw: Value = serde_json::from_str(sample(name)).unwrap();
        *raw.pointer_mut(path).unwrap() = json!({"maple": "row/v1"});
        let refused = if name.starts_with("head") {
            serde_json::from_value::<HeadMeta>(raw).is_err()
        } else {
            serde_json::from_value::<FreezeAnswer>(raw).is_err()
        };
        assert!(refused, "{name}");
    }
}

#[test]
fn sealed_history_missing_format_names_the_first_and_never_overlooks_a_missing_map() {
    let readable = formats(json!({"cedar": ["row/v1", "tool/v1"], "maple": ["row/v2"]}));
    let missing = |needed: Value| missing_format(Some(&formats(needed)), Some(&readable));
    let name = |store: &str, name: &str| {
        Err(MissingFormat::Name {
            store: store.into(),
            name: name.into(),
        })
    };
    assert_eq!(missing(json!({"cedar": ["tool/v1", "row/v1"]})), Ok(()));
    assert_eq!(
        missing(json!({"cedar": ["row/v1"], "maple": ["row/v2"]})),
        Ok(())
    );
    // The same name in another store doesn't help.
    assert_eq!(
        missing(json!({"maple": ["row/v1"]})),
        name("maple", "row/v1")
    );
    assert_eq!(
        missing(json!({"birch": ["row/v1"]})),
        name("birch", "row/v1")
    );
    // By store, then by name, whatever the order in the lists.
    assert_eq!(
        missing(json!({"maple": ["a"], "cedar": ["z", "tool/v1", "c", "d"]})),
        name("cedar", "c")
    );

    let needed = formats(json!({"cedar": ["row/v1"]}));
    let empty = Formats::new();
    for absent in [None, Some(&empty)] {
        assert_eq!(
            missing_format(Some(&needed), absent),
            Err(MissingFormat::ReadableUnknown)
        );
        assert_eq!(
            missing_format(absent, Some(&readable)),
            Err(MissingFormat::NeededUnknown)
        );
        assert_eq!(
            missing_format(absent, absent),
            Err(MissingFormat::BothUnknown)
        );
    }
    // An empty list would otherwise read as "needs nothing of this store".
    assert_eq!(
        missing(json!({"birch": []})),
        Err(MissingFormat::NeededUnknown)
    );
}

#[test]
fn sealed_history_parts_coverage_and_bounds() {
    let parts = round_trip::<Vec<SealedPart>>("parts.json");
    let gap: Vec<SealedPart> = serde_json::from_str(sample("bad-gap.json")).unwrap();
    assert_eq!(check_parts(&parts), Ok(()));
    assert_eq!(
        check_parts(&gap),
        Err(PartsError::First { index: 2 }),
        "bad-gap.json"
    );
    // Nothing is closed yet. After parts, an empty list would lose them.
    assert_eq!(check_parts(&[]), Ok(()));
    assert_eq!(check_successor(&[], &[]), Ok(()));
    assert_eq!(check_successor(&[], &parts), Ok(()));
    assert_eq!(
        check_successor(&parts, &[]),
        Err(SuccessorError::Removed { index: 0 })
    );
    assert_eq!(
        check_parts(&vec![parts[0].clone(); 257]),
        Err(PartsError::Length)
    );

    type EditPart = fn(&mut SealedPart);
    for (edit, expected) in [
        (
            (|p| p.store = "bad store".into()) as EditPart,
            PartsError::Store { index: 1 },
        ),
        (
            |p| p.locator = "é".repeat(513),
            PartsError::Locator { index: 1 },
        ),
        (
            |p| p.incarnation.clear(),
            PartsError::Incarnation { index: 1 },
        ),
        (
            |p| p.position = "x".repeat(257),
            PartsError::Position { index: 1 },
        ),
        (|p| p.tag_before += 1, PartsError::TagBefore { index: 1 }),
        (
            |p| p.through.ordinal = p.first - 1,
            PartsError::ThroughOrdinal { index: 1 },
        ),
        (
            |p| p.through.tag_checkpoint = p.tag_before - 1,
            PartsError::ThroughTagCheckpoint { index: 1 },
        ),
    ] {
        let mut bad = parts.clone();
        edit(&mut bad[1]);
        assert_eq!(check_parts(&bad), Err(expected));
    }
}

#[test]
fn sealed_history_successor_preserves_the_saved_prefix() {
    let saved = round_trip::<Vec<SealedPart>>("parts.json");
    let grown = round_trip::<Vec<SealedPart>>("parts-grown.json");
    assert_eq!(check_successor(&[], &saved), Ok(()));
    assert_eq!(check_successor(&saved, &saved), Ok(()));
    assert_eq!(check_successor(&saved, &grown), Ok(()));
    for (name, expected) in [
        ("bad-removed.json", SuccessorError::Removed { index: 2 }),
        (
            "bad-incarnation.json",
            SuccessorError::ChangedLastIdentity { index: 2 },
        ),
        (
            "bad-border-back.json",
            SuccessorError::OrdinalWentBack { index: 2 },
        ),
        (
            "bad-gap.json",
            SuccessorError::New(PartsError::First { index: 2 }),
        ),
        (
            "bad-earlier-position.json",
            SuccessorError::ChangedEarlierPart { index: 0 },
        ),
        (
            "bad-tag-back.json",
            SuccessorError::TagCheckpointWentBack { index: 2 },
        ),
        (
            "bad-border-mid.json",
            SuccessorError::ChangedMidAtSameOrdinal { index: 2 },
        ),
    ] {
        let new: Vec<SealedPart> = serde_json::from_str(sample(name)).unwrap();
        assert_eq!(check_successor(&saved, &new), Err(expected), "{name}");
    }
}

#[test]
fn sealed_history_move_requests_and_answers() {
    let freeze = round_trip::<FreezeRequest>("freeze-request.json");
    assert_eq!(freeze.sealed.unwrap().input_limit, Some(4096));
    for (name, idle, fits) in [
        ("freeze-draining.json", false, None),
        ("freeze-sealing.json", false, None),
        ("freeze-fits.json", true, Some(true)),
        ("freeze-does-not-fit.json", true, Some(false)),
        ("freeze-too-large.json", true, Some(false)),
        ("freeze-no-seal.json", true, None),
    ] {
        let answer = round_trip::<FreezeAnswer>(name);
        assert_eq!(answer.idle, idle, "{name}");
        assert_eq!(answer.through.is_some(), idle, "{name}");
        assert_eq!(
            answer.sealed.as_ref().map(|sealed| sealed.fits),
            fits,
            "{name}"
        );
        if let Some(sealed) = answer.sealed {
            let measured = (name == "freeze-too-large.json").then_some(231_400);
            assert_eq!(sealed.size, measured, "{name}");
            check_parts(&sealed.parts).unwrap();
        }
        assert_eq!(
            answer.sealing,
            (name == "freeze-sealing.json").then(|| SealingProgress::new(1500, 1650))
        );
    }
    assert!(round_trip::<ExportRequest>("export-request.json").sealed);
    assert_eq!(
        round_trip::<ImportAnswer>("import-answer.json")
            .list
            .messages,
        1
    );
    assert!(round_trip::<ImportReply>("import-answer.json")
        .list
        .is_some());
    assert_eq!(
        round_trip::<ImportReply>("import-answer-no-list.json").list,
        None
    );
    let leave = round_trip::<LeaveRequest>("leave-request.json");
    assert_eq!(leave.move_id, "move-one");
    round_trip::<LeaveAnswer>("leave-answer.json");
    let release = round_trip::<ReleasePartRequest>("release-part-request.json");
    assert_eq!(
        release.part,
        round_trip::<Vec<SealedPart>>("parts.json")[0].part_ref()
    );
    assert!(round_trip::<ReleasePartAnswer>("release-part-answer.json").released);
    assert!(!round_trip::<ReleasePartAnswer>("release-part-replay.json").released);
}

#[test]
fn sealed_history_request_members_are_strict_and_answer_members_are_lenient() {
    let request: Value = serde_json::from_str(sample("freeze-request.json")).unwrap();
    for path in ["", "/sealed", "/sealed/to", "/sealed/to/model"] {
        let mut bad = request.clone();
        bad.pointer_mut(path).unwrap()["unexpected"] = json!(17);
        assert!(
            serde_json::from_value::<FreezeRequest>(bad).is_err(),
            "{path}"
        );
    }
    let request: Value = serde_json::from_str(sample("import-request.json")).unwrap();
    for path in [
        "",
        "/package",
        "/model",
        "/sealed",
        "/sealed/parts/0",
        "/sealed/parts/0/through",
    ] {
        let mut bad = request.clone();
        bad.pointer_mut(path).unwrap()["unexpected"] = json!(17);
        assert!(
            serde_json::from_value::<ImportRequest>(bad).is_err(),
            "{path}"
        );
    }
    let mut request: Value = serde_json::from_str(sample("export-request.json")).unwrap();
    request["sealed"] = json!(false);
    assert!(serde_json::from_value::<ExportRequest>(request).is_err());
    assert!(serde_json::from_value::<LeaveRequest>(
        json!({"move_id":"m","request_key":"k","other": 1})
    )
    .is_err());
    let mut release: Value = serde_json::from_str(sample("release-part-request.json")).unwrap();
    release["part"]["other"] = json!(1);
    assert!(serde_json::from_value::<ReleasePartRequest>(release).is_err());

    let mut future: Value = serde_json::from_str(sample("freeze-fits.json")).unwrap();
    for path in [
        "",
        "/through",
        "/sealed",
        "/sealed/parts/0",
        "/sealed/parts/0/through",
    ] {
        future.pointer_mut(path).unwrap()["extra"] = json!(17);
    }
    assert_eq!(
        serde_json::from_value::<FreezeAnswer>(future).unwrap(),
        round_trip::<FreezeAnswer>("freeze-fits.json")
    );
    assert_eq!(
        serde_json::from_value::<LeaveAnswer>(json!({"extra":17})).unwrap(),
        LeaveAnswer::default()
    );
}

#[test]
fn sealed_history_package_bytes_and_border() {
    let imported = round_trip::<ImportRequest>("import-request.json");
    let exported = round_trip::<ExportAnswer>("export-answer.json");
    let package = sample("export-package.jsonl").as_bytes();
    let sha256 = format!("{:x}", Sha256::digest(package));
    assert_eq!(exported.sha256, sha256);
    assert_eq!(imported.package.sha256, sha256);
    assert_eq!(exported.bytes, package.len() as u64);
    assert_eq!(imported.package.bytes, package.len() as u64);
    for (name, count) in [
        ("export-package.jsonl", 1),
        ("export-empty-package.jsonl", 0),
    ] {
        let bytes = sample(name).as_bytes();
        let mut decoded = Decoder::new(bytes).unwrap();
        let header = decoded.header().clone();
        assert_eq!(header.sealed, imported.sealed);
        let mut writer = Encoder::new(Vec::new(), header).unwrap();
        while let Some(row) = decoded.next_entry().unwrap() {
            assert_eq!(row.entry.source_entry, 1651);
            writer.write_entry(&row.entry).unwrap();
        }
        assert_eq!(decoded.entries_read(), count);
        decoded.finish().unwrap();
        assert_eq!(writer.finish().unwrap(), bytes, "{name}");
    }
    // A young chat: no part, so the package begins with message 1.
    let young = |ordinal: u64| {
        let mut value: Value =
            serde_json::from_str(sample("export-package.jsonl").lines().next().unwrap()).unwrap();
        value["sealed"]["parts"] = json!([]);
        value.as_object_mut().unwrap().remove("tag_floor");
        value["through"] = json!({"mid": "msg-first", "source_entry": 1});
        value["entries"] = json!(1);
        value["media"] = json!({"count": 0, "bytes": 0});
        let entry = json!({"source_entry": ordinal, "source_mid": "msg-first", "role": "user", "parts": []});
        format!("{value}\n{entry}\n")
    };
    let first = young(1);
    let mut decoded = Decoder::new(first.as_bytes()).unwrap();
    assert!(decoded.header().sealed.as_ref().unwrap().parts.is_empty());
    assert_eq!(decoded.next_entry().unwrap().unwrap().entry.source_entry, 1);
    assert!(decoded.next_entry().unwrap().is_none());
    decoded.finish().unwrap();
    let mut decoded = Decoder::new(young(0).leak().as_bytes()).unwrap();
    assert_eq!(
        decoded.next_entry().unwrap_err().reason,
        ErrorReason::EntryOrder
    );
    let too_early = sample("export-package.jsonl").replace(
        "\"source_entry\":1651,\"source_mid\"",
        "\"source_entry\":1650,\"source_mid\"",
    );
    let mut decoded = Decoder::new(too_early.as_bytes()).unwrap();
    assert_eq!(
        decoded.next_entry().unwrap_err().reason,
        ErrorReason::EntryOrder
    );
    let empty_wrong_border = sample("export-empty-package.jsonl").replacen(
        "\"through\":{\"mid\":\"msg-1650\"",
        "\"through\":{\"mid\":\"different\"",
        1,
    );
    assert_eq!(
        Decoder::new(empty_wrong_border.as_bytes())
            .unwrap()
            .finish()
            .unwrap_err()
            .reason,
        ErrorReason::ThroughMismatch
    );
}

#[test]
fn sealed_history_package_carries_what_the_move_list_needs() {
    let bytes = sample("export-package-compaction.jsonl");
    let mut decoded = Decoder::new(bytes.as_bytes()).unwrap();
    let header = decoded.header().clone();
    let compaction = header.compaction.clone().unwrap();
    assert_eq!(compaction.provider, "memory-module");
    assert_eq!(
        compaction,
        Compaction::new("memory-module", "head")
            .with_view(json!({"version": 7, "checksum": "0".repeat(64), "edits": []}))
    );
    let mut writer = Encoder::new(Vec::new(), header.clone()).unwrap();
    while let Some(row) = decoded.next_entry().unwrap() {
        writer.write_entry(&row.entry).unwrap();
    }
    assert_eq!(writer.finish().unwrap(), bytes.as_bytes());

    let refused = |change: fn(&mut Header)| {
        let mut header = header.clone();
        change(&mut header);
        Encoder::new(Vec::new(), header)
            .err()
            .map(|error| error.reason)
    };
    let invalid = Some(ErrorReason::InvalidCompaction);
    let set = |change: fn(&mut Compaction)| {
        let mut header = header.clone();
        change(header.compaction.as_mut().unwrap());
        Encoder::new(Vec::new(), header)
            .err()
            .map(|error| error.reason)
    };
    assert_eq!(refused(|_| ()), None);
    assert_eq!(refused(|header| header.compaction = None), None);
    assert_eq!(refused(|header| header.sealed = None), invalid);
    // The border's own number is 1140.
    assert_eq!(header.tag_floor, Some(1152));
    assert_eq!(refused(|header| header.tag_floor = Some(1140)), None);
    assert_eq!(refused(|header| header.tag_floor = None), None);
    assert_eq!(
        refused(|header| header.tag_floor = Some(1139)),
        Some(ErrorReason::InvalidTagFloor)
    );
    // The recorded header is of an exporter that didn't name the session yet.
    assert_eq!(
        header.source_session().unwrap_err().reason,
        ErrorReason::MissingSourceSession
    );
    let mut named = header.clone();
    named.source = named.source.with_session("session-maple");
    assert_eq!(named.source_session(), Ok("session-maple"));
    let line = serde_json::to_string(&named).unwrap();
    assert!(line.contains(r#""session":"session-maple""#), "{line}");
    assert_eq!(serde_json::from_str::<Header>(&line).unwrap(), named);
    let null = line.replacen(r#""session":"session-maple""#, r#""session":null"#, 1);
    assert!(serde_json::from_str::<Header>(&null).is_err());
    assert_eq!(
        refused(|header| header.source.session = Some(String::new())),
        Some(ErrorReason::InvalidSourceSession)
    );
    assert_eq!(set(|compaction| compaction.view = None), None);
    assert_eq!(set(|compaction| compaction.provider.clear()), invalid);
    assert_eq!(set(|compaction| compaction.preset.clear()), invalid);
    assert_eq!(
        set(|compaction| compaction.view = Some(json!("text"))),
        invalid
    );
    let unknown = bytes.replacen("\"preset\"", "\"extra\":1,\"preset\"", 1);
    assert_eq!(
        Decoder::new(unknown.as_bytes()).err().unwrap().reason,
        ErrorReason::MalformedLine
    );
}

#[test]
fn sealed_history_read_opt_in_and_closed_rows() {
    let request = round_trip::<ReadRequest>("read-request.json");
    let raw = round_trip::<HistoryRequest>("history-request.json");
    let display = round_trip::<HistoryRequest>("history-display-request.json");
    assert!(request.include_sealed && raw.include_sealed && display.include_sealed);
    for check in [
        request.check_include_sealed::<&str>(&[]),
        raw.check_include_sealed::<&str>(&[]),
        display.check_include_sealed::<&str>(&[]),
    ] {
        assert_eq!(check, Err("include_sealed"));
    }
    let groups = [runner::capabilities::SEALED_HISTORY];
    assert_eq!(request.check_include_sealed(&groups), Ok(()));
    assert_eq!(raw.check_include_sealed(&groups), Ok(()));
    let false_read: ReadRequest = serde_json::from_value(json!({"include_sealed":false})).unwrap();
    let false_history: HistoryRequest =
        serde_json::from_value(json!({"include_sealed":false})).unwrap();
    assert_eq!(serde_json::to_value(false_read).unwrap(), json!({}));
    assert_eq!(serde_json::to_value(false_history).unwrap(), json!({}));
    assert_eq!(serde_json::to_string(&ReadRequest::tail()).unwrap(), "{}");
    assert_eq!(
        serde_json::to_string(&HistoryRequest::newest()).unwrap(),
        "{}"
    );
    assert_eq!(
        serde_json::to_string(&ReadRequest::tail().with_sealed_first(false)).unwrap(),
        "{}"
    );
    assert_eq!(
        serde_json::to_string(&HistoryRequest::newest().with_sealed_first(false)).unwrap(),
        "{}"
    );
    assert!(
        !serde_json::from_str::<ReadRequest>("{}")
            .unwrap()
            .include_sealed
    );
    assert!(
        !serde_json::from_str::<HistoryRequest>("{}")
            .unwrap()
            .include_sealed
    );

    for name in ["read-closed.json", "read-at-border.json"] {
        let page = round_trip::<ReadPage>(name);
        assert_eq!(page.row_shape.as_deref(), Some(row_shapes::BROCA));
        if name == "read-at-border.json" {
            assert_eq!(page.next_from_ordinal, Some(1651));
            let reply = &page.messages[1];
            assert_eq!(reply.completed_at, Some(688));
            assert!(reply.tool_times[0].provider_executed);
            assert_eq!(
                reply.tool_times[0].call_carrier.as_deref(),
                Some("runner-maple")
            );
        }
    }
    let page = round_trip::<ReadPage>("read-closed-file.json");
    let row = &page.messages[0];
    let [file] = row.file_names.as_slice() else {
        panic!("one file has a name")
    };
    assert_eq!(file.name, "colors.pdf");
    assert_eq!(row.message["content"][file.part as usize]["type"], "media");

    let answer = round_trip::<TagReadAnswer>("tag-read-closed.json");
    assert_eq!(answer.row_shape.as_deref(), Some(row_shapes::BROCA));
    let own_row = TagReadAnswer::new(answer.entry.clone(), answer.part);
    assert!(serde_json::to_value(own_row)
        .unwrap()
        .get("row_shape")
        .is_none());
    assert_eq!(round_trip::<ReadPage>("read-live.json").row_shape, None);

    // A closed row has Model Runner's own blocks, never a provider's.
    for name in [
        "read-closed.json",
        "read-closed-file.json",
        "read-at-border.json",
        "history-closed.json",
        "tag-read-closed.json",
    ] {
        let (_, bytes) = FILES.iter().find(|(file, _)| *file == name).unwrap();
        let sample: Value = serde_json::from_str(bytes).unwrap();
        let rows = match sample.get("messages") {
            Some(rows) => rows.as_array().unwrap().clone(),
            None => vec![sample["entry"].clone()],
        };
        for block in rows
            .iter()
            .flat_map(|row| row["message"]["content"].as_array().unwrap())
        {
            match block["type"].as_str().unwrap() {
                "text" => {}
                "media" => assert!(block["byte_size"].is_u64(), "{name}"),
                "tool_call" => {
                    assert!(block["tool_call_id"].is_string(), "{name}");
                    assert!(block["tool_name"].is_string(), "{name}");
                }
                other => panic!("{name}: `{other}` isn't a block these samples use"),
            }
        }
    }
    let page = round_trip::<HistoryPage>("history-closed.json");
    assert_eq!(page.row_shape.as_deref(), Some(row_shapes::BROCA));
    assert_eq!(page.sealed_through, None);
    assert_eq!(
        round_trip::<ReadPage>("read-closed.json").sealed_through,
        None
    );
    assert_eq!(
        round_trip::<HeadMeta>("head-sealed-formats.json").sealed_through,
        None
    );
    assert_eq!(page.newer.as_deref(), Some("page-live"));
    assert!(page.messages[0].tool_times[0].provider_executed);
    page.check().unwrap();
}

#[test]
fn sealed_history_refusals_match_contract_and_retry_advice() {
    let through = SealedThrough::new(1650, "msg-1650", 1140);
    let actual = round_trip::<Vec<SealedHistoryRefusal>>("refusals.json");
    assert_eq!(
        actual,
        [
            SealedHistoryRefusal::sealed_history_required(),
            SealedHistoryRefusal::sealed_history_unavailable("unsupported"),
            SealedHistoryRefusal::harness_move_numbering_differs(1651),
            SealedHistoryRefusal::message_id_repeated("msg-1650"),
            SealedHistoryRefusal::undo_past_sealed(&through),
            SealedHistoryRefusal::session_left(),
            SealedHistoryRefusal::session_not_frozen(),
            SealedHistoryRefusal::sealed_part_in_use(),
            SealedHistoryRefusal::sealed_history_not_requested(&through),
            SealedHistoryRefusal::sealed_part_unreadable(&through, "key_unavailable"),
            SealedHistoryRefusal::sealed_history_not_carried(),
        ]
    );
    for refusal in actual {
        assert!(errors::CODES.contains(&refusal.code.as_str()));
        let row_prefix = format!("| `{}` |", refusal.code);
        let row = include_str!("../CONTRACT.md")
            .lines()
            .find(|line| line.starts_with(&row_prefix))
            .unwrap();
        let retry = refusal.code == errors::SEALED_PART_UNREADABLE;
        assert_eq!(refusal.is_retryable(), retry, "{row}");
        assert_eq!(row.ends_with("| no |"), !retry, "{row}");
    }
    assert!(!errors::is_retryable(errors::SEALED_PART_UNREADABLE));
    for (reason, expected) in [
        ("key_unavailable", true),
        ("io", true),
        ("missing", false),
        ("damaged", false),
        ("unsupported", false),
        ("mismatch", false),
        ("unknown", false),
    ] {
        assert_eq!(
            SealedHistoryRefusal::sealed_part_unreadable(&through, reason).is_retryable(),
            expected,
            "{reason}"
        );
    }
    assert!(!errors::is_retryable_with_detail(
        errors::SEALED_PART_UNREADABLE,
        None
    ));
}

#[test]
fn a_blocked_chat_says_the_word_of_the_refusal_and_an_open_one_says_nothing() {
    use cortexkit_role_llm_runner::sealed::{unavailable_reasons, SealBlocked};

    let head = round_trip::<HeadMeta>("head-seal-blocked.json");
    let blocked = SealBlocked::new(unavailable_reasons::UNSUPPORTED)
        .with_message("Message 1402 can't be sealed: a call's result is in no message.");
    assert_eq!(head.seal_blocked, Some(blocked.clone()));
    let open = round_trip::<HeadMeta>("head-sealed-formats.json");
    assert_eq!(open.seal_blocked, None);
    assert_eq!(open.with_seal_blocked(blocked), head);

    // A word from a newer runner reaches the reader unchanged.
    let mut newer = serde_json::to_value(&head).unwrap();
    newer["seal_blocked"] = serde_json::json!({"reason": "still_unknown"});
    let newer: HeadMeta = serde_json::from_value(newer).unwrap();
    assert_eq!(newer.seal_blocked, Some(SealBlocked::new("still_unknown")));
}
