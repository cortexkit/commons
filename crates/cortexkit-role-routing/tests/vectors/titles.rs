use cortexkit_role_routing::{
    capabilities::{CONSUMER_TITLES, KNOWN},
    declarations::{parse_consumer_declarations_serving, DeclarationError},
    describe::ConsumerEntry,
    parse_consumer_declarations,
    vectors::CONSUMER_TITLES_JSON,
};
use serde_json::{json, Value};

#[test]
fn consumer_title_vectors_round_trip_and_refuse_by_field() {
    let vectors: Value = serde_json::from_str(CONSUMER_TITLES_JSON).unwrap();
    let groups = [CONSUMER_TITLES];
    assert_eq!(vectors["capabilities"], json!(groups));
    assert!(KNOWN.contains(&CONSUMER_TITLES));

    let declaration =
        parse_consumer_declarations_serving(&vectors["declaration"], &groups).unwrap();
    assert_eq!(
        serde_json::to_string(&declaration).unwrap(),
        vectors["declaration_wire"].as_str().unwrap(),
    );
    declaration.validate_serving(&groups).unwrap();
    let titles: Vec<_> = declaration
        .consumers
        .iter()
        .map(|consumer| (consumer.name.as_str(), consumer.title.as_deref()))
        .collect();
    assert_eq!(
        titles,
        [
            ("example.review", Some("Code review")),
            ("example.review.deep", Some("Deep code review")),
            ("example.review.quick", None),
        ]
    );

    let entries: Vec<ConsumerEntry> =
        serde_json::from_value(vectors["describe_consumers"].clone()).unwrap();
    assert_eq!(
        serde_json::to_value(&entries).unwrap(),
        vectors["describe_consumers"]
    );
    for (entry, consumer) in entries.iter().zip(&declaration.consumers) {
        assert_eq!(entry.id, consumer.name);
        assert_eq!(entry.title, consumer.title);
    }

    for case in vectors["invalid"].as_array().unwrap() {
        assert_eq!(
            parse_consumer_declarations_serving(&case["declaration"], &groups),
            Err(DeclarationError::InvalidField {
                field: case["field"].as_str().unwrap().into(),
            }),
            "{}",
            case["name"],
        );
    }

    for case in vectors["ungated"].as_array().unwrap() {
        let parsed = parse_consumer_declarations(&case["declaration"]).unwrap();
        assert_eq!(json!(parsed.ignored), case["ignored"], "{}", case["name"]);
        assert_eq!(parsed.consumers[0].title, None, "{}", case["name"]);
        assert_eq!(
            parse_consumer_declarations_serving(&case["declaration"], KNOWN_WITHOUT_TITLES)
                .unwrap(),
            parsed
        );
    }
}

/// Other consumer declaration groups do not make titles readable.
const KNOWN_WITHOUT_TITLES: &[&str] = &[
    cortexkit_role_routing::capabilities::CONSUMER_DECLARATIONS,
    cortexkit_role_routing::capabilities::CONSUMER_PRIORITY,
    cortexkit_role_routing::capabilities::SELECT_WORKLOAD,
];
