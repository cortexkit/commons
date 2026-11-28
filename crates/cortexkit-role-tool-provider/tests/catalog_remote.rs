use cortexkit_role_tool_provider::catalog::CatalogAnswer;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn content_digest(mut catalog: Value) -> String {
    catalog.as_object_mut().unwrap().remove("catalog_digest");
    format!("{:x}", Sha256::digest(serde_jcs::to_vec(&catalog).unwrap()))
}

#[test]
fn catalog_remote_mark_round_trips_and_preserves_unmarked_digest() {
    let samples: Value = serde_json::from_str(include_str!(
        "../test-vectors/tool-provider-v1/call-modes.json"
    ))
    .unwrap();
    let sample = &samples["digests"][0];
    let wire = sample["catalog"].clone();
    let mut unmarked: CatalogAnswer = serde_json::from_value(wire.clone()).unwrap();
    assert!(unmarked.tools.iter().all(|tool| !tool.remote));
    let encoded = serde_json::to_value(&unmarked).unwrap();
    assert_eq!(
        serde_jcs::to_vec(&encoded).unwrap(),
        serde_jcs::to_vec(&wire).unwrap()
    );
    assert_eq!(content_digest(encoded), sample["content_digest"]);

    let mut expected = wire;
    expected["tools"][0]["remote"] = json!(true);
    unmarked.tools[0] = unmarked.tools[0].clone().with_remote();
    let encoded = serde_json::to_value(unmarked).unwrap();
    assert_eq!(encoded, expected);
    assert_ne!(content_digest(encoded), sample["content_digest"]);

    let mut extended = expected.clone();
    extended["tools"][0]["future_member"] = json!("ignored");
    let marked: CatalogAnswer = serde_json::from_value(extended).unwrap();
    assert!(marked.tools[0].remote);
    assert!(!marked.tools[1].remote);
    assert_eq!(serde_json::to_value(marked).unwrap(), expected);

    for invalid in [json!(false), json!("true"), Value::Null] {
        let mut bad = expected.clone();
        bad["tools"][0]["remote"] = invalid;
        assert!(serde_json::from_value::<CatalogAnswer>(bad).is_err());
    }
}
