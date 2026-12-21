use cortexkit_role_routing::{
    capabilities::{CONSUMER_DESCRIPTIONS, KNOWN},
    declarations::{parse_consumer_declarations_serving, DeclarationError},
    describe::ConsumerEntry,
    parse_consumer_declarations,
    vectors::CONSUMER_DESCRIPTIONS_JSON,
};
use serde_json::{json, Value};

#[test]
fn consumer_description_vectors_round_trip_and_refuse_by_field() {
    let vectors: Value = serde_json::from_str(CONSUMER_DESCRIPTIONS_JSON).unwrap();
    let groups = [CONSUMER_DESCRIPTIONS];
    assert_eq!(vectors["capabilities"], json!(groups));
    assert!(KNOWN.contains(&CONSUMER_DESCRIPTIONS));

    let declaration =
        parse_consumer_declarations_serving(&vectors["declaration"], &groups).unwrap();
    assert_eq!(
        serde_json::to_string(&declaration).unwrap(),
        vectors["declaration_wire"].as_str().unwrap(),
    );

    let entries: Vec<ConsumerEntry> =
        serde_json::from_value(vectors["describe_consumers"].clone()).unwrap();
    let built: Vec<_> = declaration
        .consumers
        .iter()
        .map(|consumer| {
            let entry = ConsumerEntry::new(&consumer.name, false);
            match &consumer.description {
                Some(description) => entry.with_description(description),
                None => entry,
            }
        })
        .collect();
    assert_eq!(entries, built);
    assert_eq!(
        serde_json::to_value(&built).unwrap(),
        vectors["describe_consumers"]
    );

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

    let case = &vectors["ungated"];
    assert_eq!(
        parse_consumer_declarations(&case["declaration"]),
        Err(DeclarationError::UnknownMember {
            field: case["field"].as_str().unwrap().into(),
        })
    );
}
