use std::time::Duration;

use cortexkit_role_budget::{
    decode_verdict_reply, decode_verdict_reply_with_limits, encode_verdict_reply_with_limits,
    spend_check_action, verdict_retry_pause, CatalogAnswer, LastLimits, Limits, OwnerCatalog,
    SpendCheck, SpendCheckAction, Verdict, LIVE_SPEND_CHECK_GRACE, NEW_SPEND_CHECK_WAIT,
};

#[test]
fn spend_check_catalog_table() {
    use CatalogAnswer::*;
    use SpendCheckAction::{GoOn, Wait};

    let unknown = Limits::Unknown("unchecked".into());
    let answers = [
        Some(&Limits::None),
        Some(&Limits::Set),
        Some(&unknown),
        None,
    ];
    for (catalog, expected) in [
        (
            OwnerCatalog::from_response(true, Some(true), None),
            [GoOn, Wait, Wait, Wait],
        ),
        (
            OwnerCatalog::from_response(false, Some(true), Some(LimitsKnown)),
            [GoOn; 4],
        ),
        (
            OwnerCatalog::from_response(false, None, Some(LimitsKnown)),
            [GoOn; 4],
        ),
        (
            OwnerCatalog::from_response(false, Some(false), Some(LimitsKnown)),
            [GoOn, Wait, Wait, Wait],
        ),
        (
            OwnerCatalog::from_response(false, Some(false), Some(CompleteWithoutProvider)),
            [GoOn; 4],
        ),
        (
            OwnerCatalog::IncompleteOrUnreachable { last: Some(Legacy) },
            [GoOn; 4],
        ),
        (
            OwnerCatalog::IncompleteOrUnreachable { last: None },
            [Wait; 4],
        ),
    ] {
        for (word, expected) in answers.into_iter().zip(expected) {
            assert_eq!(
                spend_check_action(SpendCheck::NoReadableVerdict, catalog, word),
                expected,
                "{catalog:?}, {word:?}"
            );
        }
    }
    let mismatch = Verdict::PlacementMismatch;
    assert_eq!(
        spend_check_action(
            SpendCheck::Readable(&mismatch),
            OwnerCatalog::Definite(Legacy),
            None
        ),
        SpendCheckAction::UseVerdict(&mismatch)
    );
}

#[test]
fn spend_check_in_flight_none_cannot_clear_set() {
    let mut state = LastLimits::default();
    let allowed = Verdict::allow();
    assert_eq!(state.word(), None);
    state.observe(1, 2, &allowed, Some(Limits::None));
    let refused = serde_json::from_str(r#"{"decision":"refuse","limit":{"scope":"overall","period":"day","limit_nanos":1,"spent_nanos":1,"resets_at_ms":100}}"#).unwrap();
    state.observe(4, 5, &refused, None);
    let mut restored: LastLimits =
        serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();
    restored.observe(3, 6, &allowed, Some(Limits::None));
    assert_eq!(restored.word(), Some(&Limits::Set));
    restored.observe(5, 7, &allowed, Some(Limits::None));
    assert_eq!(restored.word(), Some(&Limits::Set));
    restored.observe(8, 9, &allowed, Some(Limits::None));
    assert_eq!(restored.word(), Some(&Limits::None));
    restored.observe(10, 11, &allowed, None);
    assert_eq!(restored.word(), Some(&Limits::Set));
    restored.observe(12, 13, &Verdict::PlacementMismatch, Some(Limits::None));
    assert_eq!(restored.word(), Some(&Limits::Set));
}

#[test]
fn spend_check_word_vectors_preserve_legacy_bytes() {
    for (sample, expected) in [
        (
            include_str!("../test-vectors/budget-v1/verdict-allow.json"),
            None,
        ),
        (
            include_str!("../test-vectors/budget-v1/verdict-allow-limits-none.json"),
            Some(Limits::None),
        ),
        (
            include_str!("../test-vectors/budget-v1/verdict-allow-limits-none-with-hold.json"),
            Some(Limits::None),
        ),
        (
            include_str!("../test-vectors/budget-v1/verdict-allow-limits-set.json"),
            Some(Limits::Set),
        ),
        (
            r#"{"decision":"allow","limits":"future"}"#,
            Some(Limits::Unknown("future".into())),
        ),
    ] {
        let body = format!(r#"{{"result":{}}}"#, sample.trim_end());
        let (verdict, word) = decode_verdict_reply_with_limits(body.as_bytes()).unwrap();
        assert_eq!(word, expected);
        assert_eq!(decode_verdict_reply(body.as_bytes()).unwrap(), verdict);
        assert_eq!(
            encode_verdict_reply_with_limits(&verdict, word.as_ref()).unwrap(),
            body.as_bytes()
        );
    }
    assert!(
        encode_verdict_reply_with_limits(&Verdict::PlacementMismatch, Some(&Limits::None)).is_err()
    );
    assert!(
        decode_verdict_reply_with_limits(br#"{"result":{"decision":"allow","limits":null}}"#)
            .is_err()
    );
}

#[test]
fn spend_check_retry_pauses_and_bounds() {
    assert_eq!(NEW_SPEND_CHECK_WAIT.as_secs(), 60);
    assert_eq!(LIVE_SPEND_CHECK_GRACE.as_secs(), 300);
    assert_eq!(
        [0, 1, 2, 3, 4, u32::MAX].map(verdict_retry_pause),
        [1, 2, 4, 8, 15, 15].map(Duration::from_secs)
    );
}
