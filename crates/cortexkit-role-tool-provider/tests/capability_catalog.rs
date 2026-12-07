use cortexkit_role_tool_provider::{
    capability::{groups, CAPABILITY_INFO},
    catalog::{check_capability_guides, CapabilityGuide, CatalogAnswer},
    vectors::{CAPABILITY_GUIDES_JSON, CAPABILITY_INFO_JSON},
};
use serde_json::{json, Value};

#[test]
fn capability_info_vectors_match_display_info_and_groups() {
    let vectors: Value = serde_json::from_str(CAPABILITY_INFO_JSON).unwrap();
    assert_eq!(vectors["capabilities"], json!(CAPABILITY_INFO));
    for case in vectors["groups"].as_array().unwrap() {
        let tags: Vec<_> = case["tool_tags"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tag| tag.as_str().unwrap())
            .collect();
        assert_eq!(json!(groups(&tags)), case["groups"], "{}", case["name"]);
    }
}

#[test]
fn capability_guides_vectors_round_trip_and_refuse_named_fields() {
    let vectors: Value = serde_json::from_str(CAPABILITY_GUIDES_JSON).unwrap();
    for case in vectors["answers"].as_array().unwrap() {
        let answer: CatalogAnswer = serde_json::from_value(case["answer"].clone())
            .unwrap_or_else(|e| panic!("{}: {e}", case["name"]));
        check_capability_guides(&answer).unwrap_or_else(|e| panic!("{}: {e}", case["name"]));
        let encoded = serde_json::to_value(&answer).unwrap();
        if case["answer"]["capability_guides"] == json!({}) {
            assert!(encoded.get("capability_guides").is_none());
        } else {
            assert_eq!(
                encoded["capability_guides"], case["answer"]["capability_guides"],
                "{}",
                case["name"]
            );
        }
    }
    for case in vectors["refused_answers"].as_array().unwrap() {
        let decoded = serde_json::from_value::<CatalogAnswer>(case["answer"].clone());
        let error = if case["whole_answer"] == true {
            check_capability_guides(&decoded.expect("entry bounds should pass")).unwrap_err()
        } else {
            decoded.unwrap_err().to_string()
        };
        let field = case["field"].as_str().unwrap();
        assert!(
            error.starts_with(&format!("{field}:")),
            "{}: {error}",
            case["name"]
        );
    }
}

#[test]
fn capability_guides_empty_map_preserves_catalog_bytes() {
    let legacy = br#"{"generation":"g1","catalog_digest":"d1","tools":[]}"#;
    let answer = CatalogAnswer::new("g1", "d1").with_capability_guides(Default::default());
    assert_eq!(serde_json::to_vec(&answer).unwrap(), legacy);

    let entry = CapabilityGuide::new("Use a line range to read part of a file.");
    assert_eq!(
        json!(entry),
        json!({"guide": "Use a line range to read part of a file."})
    );
}

#[test]
fn compose_shows_a_section_only_when_every_required_capability_is_present() {
    use cortexkit_role_tool_provider::catalog::{CapabilityGuide, GuideSection};

    let entry = CapabilityGuide::new("Always.")
        .with_section(GuideSection::new(vec![], "Also always."))
        .with_section(GuideSection::new(
            vec!["llm.classify/v1".into()],
            "With a classifier.",
        ))
        .with_section(GuideSection::new(
            vec!["llm.classify/v1".into(), "code.read/v1".into()],
            "With both.",
        ));
    assert_eq!(entry.compose(|_| false), "Always.\n\nAlso always.");
    assert_eq!(
        entry.compose(|tag| tag == "llm.classify/v1"),
        "Always.\n\nAlso always.\n\nWith a classifier."
    );
    assert_eq!(
        entry.compose(|_| true),
        "Always.\n\nAlso always.\n\nWith a classifier.\n\nWith both."
    );
    let sections_only = CapabilityGuide::titled("Archive", "Searches the archive.")
        .with_section(GuideSection::new(vec![], "Only part."));
    assert_eq!(sections_only.compose(|_| false), "Only part.");
}
