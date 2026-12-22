use cortexkit_role_compaction::move_list::{self, CheckError, MoveList};
use cortexkit_role_compaction::{notice::NoticeRequest, setup::SetupRequest, SealedThrough};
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
    let list = serde_json::from_value::<MoveList>(good).unwrap();
    assert_eq!(list, decode::<MoveList>("move-chat.json"));
    assert!(list.view.unwrap().verify());
}
