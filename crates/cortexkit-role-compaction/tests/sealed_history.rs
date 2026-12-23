use cortexkit_role_compaction::move_list::{
    self, CheckError, EntryRef, MoveContext, MoveList, MoveProject,
};
use cortexkit_role_compaction::read::SessionRef;
use cortexkit_role_compaction::rules::{EditCost, ProviderRules, SignedParts};
use cortexkit_role_compaction::view::{Edit, EditOp, View};
use cortexkit_role_compaction::{
    notice::NoticeRequest,
    setup::{ModelRef, SetupRequest},
    SealedThrough,
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

fn directory() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sealed-history-v1")
}

fn sample(name: &str) -> Vec<u8> {
    std::fs::read(directory().join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn decode<T: DeserializeOwned>(name: &str) -> T {
    serde_json::from_slice(&sample(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn round_trip<T: DeserializeOwned + Serialize>(name: &str) -> T {
    let value: T = decode(name);
    let mut encoded = serde_json::to_vec(&value).unwrap();
    encoded.push(b'\n');
    assert_eq!(
        String::from_utf8(encoded).unwrap(),
        String::from_utf8(sample(name)).unwrap(),
        "{name}"
    );
    value
}

#[test]
fn sealed_history_sample_checksums() {
    let mut files: Vec<_> = std::fs::read_dir(directory())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    files.retain(|name| name != "SHA256SUMS");
    files.sort();
    let manifest: String = files
        .iter()
        .map(|file| format!("{:x}  {file}\n", Sha256::digest(sample(file))))
        .collect();
    assert_eq!(manifest.as_bytes(), sample("SHA256SUMS"));
}

#[test]
fn sealed_history_setup_and_notice_preserve_the_optional_border() {
    let border = SealedThrough::new(1650, "msg-1650", 1140);
    let setup = round_trip::<SetupRequest>("setup-ordinary.json");
    let notice = round_trip::<NoticeRequest>("notice-ordinary.json");
    assert_eq!(setup.sealed_through, None);
    assert_eq!(notice.sealed_through, None);
    assert_eq!(
        round_trip::<SetupRequest>("setup-sealed.json"),
        setup.with_sealed_through(border.clone())
    );
    assert_eq!(
        round_trip::<NoticeRequest>("notice-sealed.json"),
        notice.with_sealed_through(border)
    );
    let mut bad = decode::<Value>("setup-sealed.json");
    bad["sealed_through"]["ordinal"] = json!(9_007_199_254_740_992_u64);
    assert!(serde_json::from_value::<SetupRequest>(bad).is_err());
}

#[test]
fn sealed_history_move_list_samples_round_trip() {
    for name in [
        "move-empty.json",
        "move-single.json",
        "move-chat.json",
        "move-split.json",
        "move-added-between-split.json",
        "move-merged.json",
        "move-unmapped.json",
        "move-unmapped-first.json",
        "move-unmapped-alone.json",
        "move-reordered-results.json",
        "move-repeated-call-id.json",
        "move-attachment.json",
        "move-added.json",
    ] {
        let list = round_trip::<MoveList>(name);
        assert_eq!(move_list::check(&list), Ok(()), "{name}");
        if let Some(view) = list.view {
            assert!(view.verify(), "{name} applied view checksum");
        }
    }
}

#[test]
fn sealed_history_move_context_constructs_the_wire_sample() {
    let expected = decode::<MoveList>("move-single.json");
    let actual = MoveList::new(
        MoveContext {
            session: SessionRef::new("runner-cedar", "sample-harness", "session-new"),
            source_harness: "sample-harness".into(),
            source_session: "session-origin".into(),
            preset: "fixture".into(),
            project: Some(MoveProject::new("colors", "/example/projects/colors")),
            model: ModelRef::new("sample-provider", "sample-model"),
            context_window: 8192,
            output_reserve: 1024,
            rules: ProviderRules::new(SignedParts::None, EditCost::Suffix),
            now: 700,
            tag_floor: Some(1148),
        },
        SealedThrough::new(1650, "msg-1650", 1140),
        EntryRef::new(1651, "msg-1651"),
        expected.newest.clone(),
        expected.messages.clone(),
    );
    assert_eq!(actual, expected);
    assert_eq!(move_list::check(&actual), Ok(()));
}

#[test]
fn sealed_history_import_descriptor_names_the_exact_move_list_bytes() {
    use cortexkit_role_llm_runner::{sealed::ImportAnswer, vectors::sealed_history::FILES};

    let (_, import) = FILES
        .iter()
        .find(|(name, _)| *name == "import-answer.json")
        .unwrap();
    let answer: ImportAnswer = serde_json::from_str(import).unwrap();
    let bytes = sample("move-single.json");
    let list: MoveList = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(answer.list.bytes, bytes.len() as u64);
    assert_eq!(answer.list.sha256, format!("{:x}", Sha256::digest(&bytes)));
    assert_eq!(answer.list.messages, list.messages.len() as u64);
    assert_eq!(answer.session_id_new, list.session.session);
}

#[test]
fn sealed_history_move_list_rejects_bad_newest() {
    let mismatch = CheckError::NewestMismatch;
    assert_eq!(mismatch.code(), "list_unreadable");
    assert_eq!(
        move_list::check(&decode::<MoveList>("bad-newest.json")),
        Err(mismatch),
        "bad-newest.json"
    );

    let mut list = decode::<MoveList>("move-empty.json");
    list.newest.ordinal += 1;
    assert_eq!(move_list::check(&list), Err(mismatch));

    let mut list = decode::<MoveList>("move-single.json");
    list.newest.digest = "ff".repeat(32).into();
    assert_ne!(list.newest.digest, list.messages[0].entry.digest);
    assert_eq!(move_list::check(&list), Ok(()));
}

/// The whole chat moves: no border, and the first entry is number 1.
#[test]
fn sealed_history_move_list_without_a_border() {
    let mut value: Value = serde_json::from_slice(&sample("move-single.json")).unwrap();
    value.as_object_mut().unwrap().remove("sealed_through");
    let row = &mut value["messages"][0];
    row["entry"]["ordinal"] = json!(1);
    row["source"][0]["ordinal"] = json!(1);
    value["newest"]["ordinal"] = json!(1);
    value["source_newest"]["ordinal"] = json!(1);
    let view = |edits: Vec<Edit>| Some(View::seal(3, edits));
    let cut = |through: &str| {
        Edit::new(
            3,
            EditOp::Cut {
                through: through.to_owned(),
            },
        )
    };

    let mut list: MoveList = serde_json::from_value(value.clone()).unwrap();
    list.view = None;
    assert_eq!(list.border(), None);
    assert_eq!(move_list::check(&list), Ok(()));
    let written = serde_json::to_value(&list).unwrap();
    assert!(written.get("sealed_through").is_none());
    assert_eq!(serde_json::from_value::<MoveList>(written).unwrap(), list);

    // A view can drop results long before anything is summarized.
    list.view = view(vec![]);
    assert_eq!(move_list::check(&list), Ok(()));
    list.view = view(vec![cut("msg-first")]);
    let refused = move_list::check(&list).unwrap_err();
    assert_eq!(refused, CheckError::CutWithoutBorder);
    assert_eq!(refused.code(), "list_unreadable");

    // With a border the same view is fine.
    let mut sealed = decode::<MoveList>("move-single.json");
    assert!(sealed.border().is_some());
    sealed.view = view(vec![cut("msg-1650")]);
    assert_eq!(move_list::check(&sealed), Ok(()));

    list.view = None;
    list.messages.clear();
    assert_eq!(move_list::check(&list), Err(CheckError::NewestMismatch));

    // "No border" has one form on the wire.
    for border in [
        json!(null),
        json!({"ordinal": 0, "mid": "", "tag_checkpoint": 0}),
    ] {
        value["sealed_through"] = border;
        assert!(serde_json::from_value::<MoveList>(value.clone()).is_err());
    }
}

#[test]
fn sealed_history_move_list_requires_true_source_runner_entries() {
    let err = serde_json::from_slice::<MoveList>(&sample("bad-source-runner-entries.json"))
        .expect_err("bad-source-runner-entries.json must be refused");
    assert!(
        err.to_string()
            .contains("source_runner_entries must be true"),
        "{err}"
    );

    let mut list = decode::<MoveList>("move-single.json");
    list.source_runner_entries = false;
    let err = move_list::check(&list).unwrap_err();
    assert_eq!(err, CheckError::SourceRunnerEntriesNotTrue);
    assert_eq!(err.code(), "list_unreadable");
}

#[test]
fn sealed_history_move_list_rejects_bad_samples_by_rule() {
    use CheckError::*;
    for (name, err, refusal) in [
        (
            "bad-version.json",
            ListVersionUnsupported,
            "list_version_unsupported",
        ),
        (
            "bad-destination-order.json",
            DestinationOrder { row: 0 },
            "list_unreadable",
        ),
        (
            "bad-source-incomplete.json",
            SourceIncomplete { row: None },
            "source_incomplete",
        ),
        (
            "bad-source-jump.json",
            SourceIncomplete { row: Some(1) },
            "source_incomplete",
        ),
        (
            "bad-source-back.json",
            SourceIncomplete { row: Some(1) },
            "source_incomplete",
        ),
        (
            "bad-source-mid.json",
            SourceIncomplete { row: Some(1) },
            "source_incomplete",
        ),
        (
            "bad-source-twice.json",
            SourceIncomplete { row: Some(0) },
            "source_incomplete",
        ),
        (
            "bad-empty-source.json",
            SourceIncomplete { row: Some(0) },
            "source_incomplete",
        ),
        ("bad-target.json", PartMapping { row: 0 }, "list_unreadable"),
        (
            "bad-target-repeated.json",
            PartMapping { row: 0 },
            "list_unreadable",
        ),
        (
            "bad-target-twice.json",
            PartMapping { row: 0 },
            "list_unreadable",
        ),
        (
            "bad-part-twice.json",
            PartMapping { row: 0 },
            "list_unreadable",
        ),
        (
            "bad-attachment-target.json",
            PartMapping { row: 0 },
            "list_unreadable",
        ),
        (
            "bad-unmapped-late.json",
            UnmappedPart { row: 1 },
            "list_unreadable",
        ),
        (
            "bad-unmapped-and-mapped.json",
            UnmappedPart { row: 1 },
            "list_unreadable",
        ),
        (
            "bad-destination-mid.json",
            MessageIdRepeated { row: 1 },
            "message_id_repeated",
        ),
        (
            "bad-border-mid.json",
            MessageIdRepeated { row: 0 },
            "message_id_repeated",
        ),
    ] {
        assert_eq!(
            move_list::check(&decode::<MoveList>(name)),
            Err(err),
            "{name}"
        );
        assert_eq!(err.code(), refusal, "{name}");
    }
    let err = serde_json::from_slice::<MoveList>(&sample("bad-unknown-member.json")).unwrap_err();
    assert!(err.to_string().contains("unknown field `extra`"), "{err}");
}

#[test]
fn sealed_history_move_list_is_strict_except_for_existing_types() {
    let original = decode::<Value>("move-attachment.json");
    for path in [
        "",
        "/sealed_through",
        "/source_newest",
        "/messages/0",
        "/messages/0/source/0",
        "/messages/0/source/0/parts/0",
        "/messages/0/source/0/parts/0/attachments/0",
    ] {
        let mut bad = original.clone();
        bad.pointer_mut(path).unwrap()["unexpected"] = json!(true);
        let err = serde_json::from_value::<MoveList>(bad).unwrap_err();
        assert!(
            err.to_string().contains("unknown field `unexpected`"),
            "{path}: {err}"
        );
    }
    let mut bad = original;
    bad["source_newest"] = json!([1651, "msg-1651"]);
    assert!(serde_json::from_value::<MoveList>(bad).is_err());
    let mut good = decode::<Value>("move-chat.json");
    good["view"]["new_view_fact"] = json!(true);
    good["messages"][0]["entry"]["new_entry_fact"] = json!(true);
    for field in ["session", "model", "rules", "newest"] {
        good[field]["ignored_future_member"] = json!(true);
    }
    let list = serde_json::from_value::<MoveList>(good).unwrap();
    assert_eq!(list, decode::<MoveList>("move-chat.json"));
    assert!(list.view.unwrap().verify());
}

#[test]
fn sealed_history_move_list_metadata_decode_checks() {
    for (name, diagnosis) in [
        ("bad-missing-window.json", "missing field `context_window`"),
        ("bad-before-newest.json", "unknown field `before_newest`"),
    ] {
        let err = serde_json::from_slice::<MoveList>(&sample(name)).unwrap_err();
        assert!(err.to_string().contains(diagnosis), "{name}: {err}");
    }
    let original = decode::<Value>("move-single.json");
    let mut bad = original.clone();
    bad["project"]["extra"] = json!(true);
    let err = serde_json::from_value::<MoveList>(bad).unwrap_err();
    assert!(err.to_string().contains("unknown field `extra`"), "{err}");
    for (field, invalid) in [
        ("project", json!(["colors", "/example/projects/colors"])),
        ("project", Value::Null),
        ("tag_floor", Value::Null),
        ("source_runner_entries", json!(1)),
    ] {
        let mut bad = original.clone();
        bad[field] = invalid;
        assert!(serde_json::from_value::<MoveList>(bad).is_err(), "{field}");
    }
    let mut bad = original.clone();
    bad["newest"].as_object_mut().unwrap().remove("digest");
    assert!(serde_json::from_value::<MoveList>(bad).is_err());
    for field in ["context_window", "output_reserve", "now", "tag_floor"] {
        let mut bad = original.clone();
        bad[field] = json!(9_007_199_254_740_992_u64);
        let err = serde_json::from_value::<MoveList>(bad).unwrap_err();
        assert!(
            err.to_string().contains("integer exceeds 9007199254740991"),
            "{field}: {err}"
        );
    }
}
