use cortexkit_role_compaction::{
    media::{render_media_note, MediaCount, MediaKind, MediaLongEdge, MediaNoteReason},
    notice::Conditions,
    part::{FileMedia, Part, PartBody, Transport},
    provides_media_limits,
    read::{entry_digest, Entry, Role},
    ride::{MediaLimit, MediaOver, RideAnswer, RideCause, RideRequest},
    rules::{EditCost, MediaLimits, ProviderRules, SignedParts},
    setup::{ModelRef, SetupRequest},
    wire::{self, Refusal},
    Digest, COMPACTION_MEDIA_LIMITS_PROVIDES, COMPACTION_PROVIDES,
};
use serde_json::{json, Value};

use super::{ops, request, request_round_trip, round_trip, value};

const SETUP_ALL: &str = "setup-media-limits-request.json";
const SETUP_COUNT: &str = "setup-media-count-request.json";
const MODEL_CHANGE: &str = "ride-media-model-change-request.json";
const MEDIA_RIDE: &str = "ride-media-over-limit-request.json";
const NOTHING: &str = "ride-media-over-limit-answer.json";
const BACKFILL: &str = "checksum-media-backfill.json";
const NOTES: &str = "media-notes.json";
const BAD_RULES: &str = "validation-media.json";
const BAD_RIDE: &str = "validation-media-over.json";

fn rules() -> ProviderRules {
    ProviderRules::new(SignedParts::None, EditCost::Suffix)
}

fn setup(media: MediaLimits) -> SetupRequest {
    SetupRequest::new(
        "example",
        ModelRef::new("example-provider", "example-model"),
        32_768,
        4_096,
        rules(),
        vec![RideCause::ModelChange],
        1_700_000_000_000,
    )
    .with_media_limits(Some(media), true)
}

fn count(max: u64) -> MediaLimits {
    MediaLimits::new().with_count(MediaCount::new(max, None))
}

fn conditions() -> Conditions {
    Conditions::new(
        ModelRef::new("example-provider", "new-model"),
        65_536,
        4_096,
        rules(),
    )
    .with_media_limits(Some(count(10)), true)
}

fn backfill() -> Value {
    let file = FileMedia::new("image/png", Transport::Inline).with_name("example.png");
    let entry = |file| {
        Entry::new(
            1,
            "message-image",
            Role::User,
            1_700_000_000_000,
            vec![
                Part::new(
                    "part-text",
                    PartBody::Text {
                        text: "Describe this image.".into(),
                    },
                )
                .with_tag(1),
                Part::new("part-image", PartBody::File(file)),
            ],
        )
    };
    json!({
        "before": entry(file.clone()),
        "after": entry(file.with_size(13452).with_width(640).with_height(480)),
    })
}

pub(super) fn samples() -> Vec<(&'static str, Value)> {
    let all = MediaLimits::new()
        .with_count(MediaCount::new(
            30,
            Some(vec![MediaKind::Document, MediaKind::Image]),
        ))
        .with_long_edge_above(vec![
            MediaLongEdge::new(10, 2048),
            MediaLongEdge::new(20, 1024),
        ])
        .with_request_bytes(20_000_000);
    let all = request(ops::COMPACTION_SETUP, setup(all));
    let changed = RideRequest::new(vec![RideCause::ModelChange], 1_500, conditions());
    let media_ride = RideRequest::new(vec![], 1_500, conditions()).with_media_over(
        Some(vec![
            MediaOver::new(MediaLimit::Count, Some(10), Some(12)),
            MediaOver::new(MediaLimit::RequestBytes, None, Some(22_000_000)),
        ]),
        true,
    );
    let media_ride = request(ops::COMPACTION_RIDE, media_ride);
    vec![
        (
            SETUP_COUNT,
            request(ops::COMPACTION_SETUP, setup(count(30))),
        ),
        (MODEL_CHANGE, request(ops::COMPACTION_RIDE, changed)),
        (NOTHING, value(RideAnswer::Nothing)),
        (BACKFILL, backfill()),
        (NOTES, notes()),
        (BAD_RULES, bad_rules(&all)),
        (BAD_RIDE, bad_rides(&media_ride)),
        (SETUP_ALL, all),
        (MEDIA_RIDE, media_ride),
    ]
}

fn notes() -> Value {
    json!([
        {
            "mime": "image/png", "size": 13452, "reason": "request_cap",
            "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "note": "[media not shown: kind=image mime=image/png bytes=13452 sha256=0123456789ab reason=request_cap]"
        },
        {
            "mime": "application/pdf", "size": 5000000, "reason": "request_cap",
            "sha256": "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210",
            "note": "[media not shown: kind=document mime=application/pdf bytes=5000000 sha256=fedcba987654 reason=request_cap]"
        },
        {
            "mime": "audio/wav", "size": 1024, "reason": "request_cap",
            "sha256": "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789",
            "note": "[media not shown: kind=audio mime=audio/wav bytes=1024 sha256=abcdef012345 reason=request_cap]"
        },
        {
            "mime": "image/jpeg", "size": 8000000, "reason": "too_large",
            "sha256": "0022334455667788002233445566778800223344556677880022334455667788",
            "note": "[media not shown: kind=image mime=image/jpeg bytes=8000000 sha256=002233445566 reason=too_large]"
        },
        {
            "mime": "video/mp4", "size": 76543, "reason": "modality",
            "sha256": "0011aabbccddeeff0011aabbccddeeff0011aabbccddeeff0011aabbccddeeff",
            "note": "[media not shown: kind=video mime=video/mp4 bytes=76543 sha256=0011aabbccdd reason=modality]"
        }
    ])
}

fn invalid(request: Value, field: &str, message: &str) -> Value {
    json!({
        "request": request,
        "refusal": {"code": "invalid_params", "message": message, "detail": {"field": field}},
    })
}

fn bad_rules(setup: &Value) -> Value {
    let mut unsorted_kinds = setup.clone();
    unsorted_kinds["params"]["rules"]["media"]["count"]["kinds"] = json!(["image", "document"]);
    let mut repeated_threshold = setup.clone();
    repeated_threshold["params"]["rules"]["media"]["long_edge_above"][1]["above"] = json!(10);
    let mut too_many_bytes = setup.clone();
    too_many_bytes["params"]["rules"]["media"]["request_bytes"] = json!(9_007_199_254_740_992_u64);
    json!([
        invalid(
            unsorted_kinds,
            "rules.media.count.kinds",
            "kinds must be sorted without repeats"
        ),
        invalid(
            repeated_threshold,
            "rules.media.long_edge_above",
            "long_edge_above must ascend by above without repeats"
        ),
        invalid(
            too_many_bytes,
            "rules.media.request_bytes",
            "integer exceeds 9007199254740991"
        ),
    ])
}

fn bad_rides(ride: &Value) -> Value {
    let mut no_cause = ride.clone();
    no_cause["params"]["causes"] = json!(["model_change"]);
    let mut missing_detail = ride.clone();
    missing_detail["params"]
        .as_object_mut()
        .unwrap()
        .remove("media_over");
    let mut too_many_bytes = ride.clone();
    too_many_bytes["params"]["media_over"][1]["actual"] = json!(9_007_199_254_740_992_u64);
    json!([
        invalid(
            no_cause,
            "media_over",
            "media_over requires media_over_limit"
        ),
        invalid(
            missing_detail,
            "media_over",
            "media_over is required with media_over_limit"
        ),
        invalid(
            too_many_bytes,
            "media_over[1].actual",
            "integer exceeds 9007199254740991"
        ),
    ])
}

pub(super) fn check(name: &str, json: &Value) -> bool {
    match name {
        SETUP_ALL | SETUP_COUNT | MODEL_CHANGE | MEDIA_RIDE => {
            let (method, params) = wire::decode(&serde_json::to_vec(json).unwrap()).unwrap();
            match name {
                SETUP_ALL | SETUP_COUNT => {
                    assert_eq!(method, ops::COMPACTION_SETUP);
                    request_round_trip::<SetupRequest>(&method, params, json.clone());
                }
                _ => {
                    assert_eq!(method, ops::COMPACTION_RIDE);
                    request_round_trip::<RideRequest>(&method, params, json.clone());
                }
            }
        }
        NOTHING => {
            round_trip::<RideAnswer>(json.clone());
            assert_eq!(
                serde_json::from_value::<RideAnswer>(json.clone()).unwrap(),
                RideAnswer::Nothing
            );
        }
        BACKFILL => check_backfill(json),
        NOTES => {
            for case in json.as_array().unwrap() {
                let sha = Digest::from(case["sha256"].as_str().unwrap());
                let reason = serde_json::from_value(case["reason"].clone()).unwrap();
                assert_eq!(
                    render_media_note(
                        case["mime"].as_str().unwrap(),
                        case["size"].as_u64().unwrap(),
                        sha.as_bytes().unwrap(),
                        reason
                    ),
                    case["note"].as_str().unwrap()
                );
            }
        }
        BAD_RULES | BAD_RIDE => {
            for case in json.as_array().unwrap() {
                let (method, params) =
                    wire::decode(&serde_json::to_vec(&case["request"]).unwrap()).unwrap();
                let refusal = match name {
                    BAD_RULES => {
                        assert_eq!(method, ops::COMPACTION_SETUP);
                        wire::params::<SetupRequest>(params).unwrap_err()
                    }
                    _ => {
                        assert_eq!(method, ops::COMPACTION_RIDE);
                        wire::params::<RideRequest>(params).unwrap_err()
                    }
                };
                round_trip::<Refusal>(case["refusal"].clone());
                assert_eq!(value(refusal), case["refusal"]);
            }
        }
        _ => return false,
    }
    true
}

fn check_backfill(sample: &Value) {
    for form in ["before", "after"] {
        round_trip::<Entry>(sample[form].clone());
        let entry: Entry = serde_json::from_value(sample[form].clone()).unwrap();
        assert_eq!(
            entry.digest,
            entry_digest(entry.role, entry.notice.as_ref(), &entry.parts)
        );
    }
    assert_ne!(sample["before"]["digest"], sample["after"]["digest"]);
    assert_ne!(
        sample["before"]["parts"][1]["digest"],
        sample["after"]["parts"][1]["digest"]
    );
    let mut after = sample["after"].clone();
    let part = after["parts"][1].as_object_mut().unwrap();
    assert_eq!(part.remove("size"), Some(json!(13452)));
    assert_eq!(part.remove("width"), Some(json!(640)));
    assert_eq!(part.remove("height"), Some(json!(480)));
    after["parts"][1]["digest"] = sample["before"]["parts"][1]["digest"].clone();
    after["digest"] = sample["before"]["digest"].clone();
    assert_eq!(
        sample["before"], after,
        "only the file metadata and digests change"
    );
}

#[test]
fn media_limits_projection_omits_members_and_causes_for_legacy_providers() {
    assert_eq!(
        COMPACTION_MEDIA_LIMITS_PROVIDES,
        "compaction-media-limits/v1"
    );
    for version in [
        "compaction-media-limits/v2",
        "compaction-media-limits/v1-extra",
    ] {
        assert!(!provides_media_limits(&[version.into()]));
    }
    for declared in [false, true] {
        let mut provides = vec![COMPACTION_PROVIDES.into()];
        if declared {
            provides.push(COMPACTION_MEDIA_LIMITS_PROVIDES.into());
        }
        assert_eq!(provides_media_limits(&provides), declared);
        let projected = setup(count(30)).with_media_limits(Some(count(10)), declared);
        let wire = value(projected);
        assert_eq!(
            wire["rules"].get("media"),
            declared.then_some(&json!({"count": {"max": 10}}))
        );
        assert_eq!(
            wire["detects"],
            if declared {
                json!(["model_change", "media_over_limit"])
            } else {
                json!(["model_change"])
            }
        );
        let no_limits = setup(count(30)).with_media_limits(None, declared);
        assert!(no_limits.rules.media.is_none());
        assert!(!no_limits.detects.contains(&RideCause::MediaOverLimit));

        let conditions = conditions().with_media_limits(Some(count(5)), declared);
        assert_eq!(
            value(&conditions)["rules"].get("media"),
            declared.then_some(&json!({"count": {"max": 5}}))
        );
        let detail = vec![MediaOver::new(MediaLimit::Count, Some(10), None)];
        let ride = RideRequest::new(vec![RideCause::ModelChange], 1_500, self::conditions())
            .with_media_over(Some(detail.clone()), true)
            .with_media_over(Some(detail), declared);
        let wire = value(ride);
        assert_eq!(wire["conditions"]["rules"].get("media").is_some(), declared);
        assert_eq!(
            wire.get("media_over"),
            declared.then_some(&json!([{"limit": "count", "value": 10}]))
        );
        assert_eq!(
            wire["causes"],
            if declared {
                json!(["model_change", "media_over_limit"])
            } else {
                json!(["model_change"])
            }
        );
    }
}

#[test]
fn media_limits_ride_preserves_cache_status_and_checks_cause_pairing() {
    let ride = RideRequest::new(vec![], 1_500, conditions()).with_media_over(Some(vec![]), true);
    assert!(ride.has(RideCause::MediaOverLimit));
    assert!(!ride.cache_lost());
    let wire = value(&ride);
    assert_eq!(wire["media_over"], json!([]));
    assert_eq!(wire::params::<RideRequest>(wire).unwrap(), ride);
    let mut invalid = ride.clone();
    invalid.media_over = None;
    assert!(serde_json::to_value(invalid).is_err());
    let mut invalid = ride;
    invalid.causes = vec![RideCause::ModelChange];
    assert!(serde_json::to_value(&invalid).is_err());
    assert!(invalid.with_media_over(None, true).cache_lost());
}

#[test]
fn media_limits_closed_values_and_remaining_integer_fields() {
    let fixtures = samples();
    let params = |name| fixtures.iter().find(|(key, _)| *key == name).unwrap().1["params"].clone();
    for (pointer, field, invalid) in [
        ("/count/kinds", "count.kinds", json!(["image", "image"])),
        ("/count/kinds/0", "count.kinds[0]", json!("audio")),
        ("/count/max", "count.max", json!(-1)),
        (
            "/long_edge_above/0/above",
            "long_edge_above[0].above",
            json!(9_007_199_254_740_992_u64),
        ),
        ("/long_edge_above/1/above", "long_edge_above", json!(5)),
        ("/long_edge_above/1/px", "long_edge_above[1].px", json!(1.5)),
    ] {
        let mut setup = params(SETUP_ALL);
        *setup["rules"]["media"].pointer_mut(pointer).unwrap() = invalid;
        let refusal = wire::params::<SetupRequest>(setup).unwrap_err();
        assert_eq!(refusal.code, "invalid_params");
        assert_eq!(
            refusal.detail.unwrap()["field"],
            format!("rules.media.{field}")
        );
    }
    for (member, invalid) in [("limit", json!("per_item")), ("value", json!(-1))] {
        let mut ride = params(MEDIA_RIDE);
        ride["media_over"][0][member] = invalid;
        let refusal = wire::params::<RideRequest>(ride).unwrap_err();
        assert_eq!(refusal.code, "invalid_params");
        assert_eq!(
            refusal.detail.unwrap()["field"],
            format!("media_over[0].{member}")
        );
    }
    let mut ride = params(MEDIA_RIDE);
    ride["causes"] = json!(["model_change"]);
    ride["media_over"] = Value::Null;
    let refusal = wire::params::<RideRequest>(ride).unwrap_err();
    assert_eq!(refusal.code, "invalid_params");
    assert_eq!(refusal.detail.unwrap()["field"], "media_over");
    let max = 9_007_199_254_740_991_u64;
    let setup = value(setup(count(0).with_request_bytes(max)));
    assert!(wire::params::<SetupRequest>(setup).is_ok());
}

#[test]
fn media_limits_note_reason_words_are_fixed() {
    use MediaNoteReason::*;

    for (reason, word) in [
        (RequestCap, "request_cap"),
        (TooLarge, "too_large"),
        (Modality, "modality"),
        (Carrier, "carrier"),
        (Mime, "mime"),
        (Aged, "aged"),
        (Undecodable, "undecodable"),
        (StoreFailed, "store_failed"),
        (Provenance, "provenance"),
        (NotRequested, "not_requested"),
    ] {
        assert_eq!(
            serde_json::from_value::<MediaNoteReason>(json!(word)).unwrap(),
            reason
        );
        assert_eq!(reason.as_str(), word);
    }
    for word in ["unsupported", "item_too_large"] {
        assert!(serde_json::from_value::<MediaNoteReason>(json!(word)).is_err());
    }
}
