use super::*;
use cortexkit_role_routing::{engine_declarations::*, select_media::*};

#[test]
fn route_select_media_preferred_declarations() {
    let file = load("route-select-media-preferred.json");
    assert_eq!(file["group"], capabilities::SELECT_MEDIA_PREFERRED);
    for case in cases(&file, "declarations") {
        let name = name(case);
        let parsed = parse_engine_declarations(&case["slot"]).unwrap();
        assert_eq!(json!(parsed.engines), case["slot"]["engines"], "{name}");
        assert_eq!(json!(parsed.preferred), case["preferred"], "{name}");
        let ignored: Vec<Value> = parsed
            .ignored_preferred
            .iter()
            .map(|ignored| {
                json!({
                    "field": ignored.field,
                    "reason": ignored.reason.as_str(),
                    "expected": ignored.reason.is_expected(),
                })
            })
            .collect();
        assert_eq!(json!(ignored), case["ignored"], "{name}");

        // What is written out again holds the usable entries and nothing about the others.
        let mut written = json!({"engines": case["slot"]["engines"]});
        if !parsed.preferred.is_empty() {
            written["preferred"] = case["preferred"].clone();
        }
        assert_eq!(json!(parsed), written, "{name}");
    }
}

#[test]
fn route_select_media_preferred_answers() {
    let file = load("route-select-media-preferred.json");
    for case in cases(&file, "answers") {
        let name = name(case);
        let request =
            parse_select_media_request(&case["params"], capabilities::KNOWN, &["transcribe"])
                .unwrap();
        let answer: SelectMediaAnswer = round_trip(name, &case["answer"], &case["answer"]);
        assert_eq!(check_answer(&request, &answer), Ok(()), "{name}");
        assert_eq!(answer.price, None, "{name}");
    }
}
