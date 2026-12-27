//! Reads the repository's `test-vectors/phrases-v1` samples. The `test-vectors`
//! feature keeps default tests runnable from the published crate alone.

use cortexkit_causes::{CauseList, Text};
use serde_json::Value;
use std::path::PathBuf;

fn read(name: &str) -> Vec<u8> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../test-vectors/phrases-v1");
    std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("read vector {name}: {e}"))
}

fn json(name: &str) -> Value {
    serde_json::from_slice(&read(name)).unwrap_or_else(|e| panic!("decode vector {name}: {e}"))
}

fn round_trip(value: &Value) -> Text {
    let text = Text::from_json(value).unwrap_or_else(|e| panic!("read {value}: {e}"));
    assert_eq!(text.check(), Ok(()));
    assert_eq!(serde_json::from_value::<Text>(value.clone()).unwrap(), text);
    assert_eq!(serde_json::to_value(&text).unwrap(), *value);
    text
}

#[test]
fn phrases_vectors_round_trip_each_text_form() {
    let texts = json("texts.json");
    let phrase = round_trip(&texts["phrase"]);
    assert_eq!(
        phrase.phrases().next().unwrap().module.as_deref(),
        Some("parcel-desk")
    );
    assert_eq!(round_trip(&texts["as_written"]), Text::AsWritten);
    let joined = round_trip(&texts["joined"]);
    assert_eq!(
        joined
            .phrases()
            .map(|p| p.code.as_str())
            .collect::<Vec<_>>(),
        ["delivery_requested", "parcel_title"]
    );
}

#[test]
fn phrases_vectors_card_uses_the_canonical_list() {
    let bytes = read("list.json");
    let list = CauseList::parse(&bytes).unwrap();
    assert_eq!(list.to_json().as_bytes(), bytes);

    let words = json("words.json");
    let facts = words["facts"].as_array().unwrap();
    let options = words["options"].as_array().unwrap();
    assert_eq!((facts.len(), options.len()), (2, 2));
    for member in [&words["title"], &words["prompt"]]
        .into_iter()
        .chain(
            facts
                .iter()
                .flat_map(|fact| [&fact["label"], &fact["value"]]),
        )
        .chain(options.iter().map(|option| &option["label"]))
    {
        assert_eq!(list.allows_text(&round_trip(member)), Ok(0), "{member}");
    }
}

#[test]
fn phrases_vectors_refuse_invalid_texts() {
    let samples = json("refused-texts.json");
    for sample in samples.as_array().unwrap() {
        let text = &sample["text"];
        let error = Text::from_json(text).unwrap_err();
        assert_eq!(
            error.to_string(),
            sample["reason"].as_str().unwrap(),
            "{}",
            sample["name"]
        );
        assert!(
            serde_json::from_value::<Text>(text.clone()).is_err(),
            "{}",
            sample["name"]
        );
    }
}

#[test]
fn phrases_vectors_refuse_invalid_lists() {
    let samples = json("refused-lists.json");
    for sample in samples.as_array().unwrap() {
        let list = serde_json::to_vec(&sample["list"]).unwrap();
        let error = CauseList::parse(list).unwrap_err();
        assert_eq!(
            error.kind(),
            sample["reason"].as_str().unwrap(),
            "{}",
            sample["name"]
        );
    }
}
