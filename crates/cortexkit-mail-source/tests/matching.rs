use std::collections::HashSet;

use cortexkit_mail_source::{
    matches, Address, Message, Precision, Received, Rule, RuleEntry, RuleHistory, Sender,
    SubjectFilter,
};
use serde_json::{json, Value};

fn address(input: &str) -> Address {
    Address::parse(input).unwrap()
}

fn rule(input: &str) -> Rule {
    Rule::from_json(input).unwrap()
}

#[test]
fn matching_address_requires_one_bare_ascii_address() {
    for rejected in [
        "",
        "@example.org",
        "ada@",
        "ada@example.org@else.example.net",
        " ada@example.org",
        "Ada <ada@example.org>",
        "<ada@example.org>",
        "ada@example.org,eve@example.net",
        "ada@example.org;eve@example.net",
        "\"ada\"@example.org",
        "a*a@example.org",
        "a?a@example.org",
        "a\ta@example.org",
        "a\u{7f}a@example.org",
        "adá@example.org",
        "ada@éxample.org",
        "ada(comment)@example.org",
        "a..b@example.org",
        ".ada@example.org",
        "ada.@example.org",
        "ada@example..org",
        "ada@example.org.",
        "ada@-example.org",
        "ada@example-.org",
        "ada@localhost:25",
        "ada@[127.0.0.1]",
    ] {
        assert_eq!(
            Address::parse(rejected).unwrap_err().code(),
            "not_an_address",
            "{rejected:?}"
        );
    }
    assert!(Address::parse("o'neil+News@example.org").is_ok());
    let longest = format!("{}@example.org", "a".repeat(88));
    assert_eq!(longest.len(), 100);
    assert!(Address::parse(&longest).is_ok());
    assert_eq!(
        Address::parse(&format!("a{longest}")).unwrap_err().code(),
        "address_too_long"
    );
    assert!(Address::parse(&format!("a@{}.example.org", "a".repeat(63))).is_ok());
    assert!(Address::parse(&format!("a@{}.example.org", "a".repeat(64))).is_err());
}

#[test]
fn matching_address_preserves_spelling_but_hashes_whole_lowercase_key() {
    let a = address("Ada.L+News@Example.ORG");
    assert_eq!(a.as_str(), "Ada.L+News@Example.ORG");
    assert_eq!(a.key(), "ada.l+news@example.org");
    let mut keys = HashSet::new();
    assert!(keys.insert(a.clone()));
    assert!(!keys.insert(address("ada.l+news@example.org")));
    assert!(keys.insert(address("adal+news@example.org")));
    assert!(keys.insert(address("ada.l@example.org")));
    assert!(keys.insert(address("ada.l+news@sub.example.org")));
    assert_eq!(format!("{a:?}"), "Address(..)");
}

#[test]
fn matching_subject_validation_uses_unicode_scalar_count_and_rejects_controls() {
    assert!(SubjectFilter::parse(&"🦀".repeat(256)).is_ok());
    assert_eq!(
        SubjectFilter::parse(&"🦀".repeat(257)).unwrap_err().code(),
        "subject_too_long"
    );
    for blank in ["", " \u{2003}\u{a0}"] {
        assert_eq!(
            SubjectFilter::parse(blank).unwrap_err().code(),
            "blank_subject_filter"
        );
    }
    for control in ["before\nafter", "before\u{85}after"] {
        assert_eq!(
            SubjectFilter::parse(control).unwrap_err().code(),
            "subject_control_character"
        );
    }
    let filter = SubjectFilter::parse(" Café ").unwrap();
    assert_eq!(filter.as_str(), " Café ");
    assert!(!filter.matches(Some("café")));
    assert!(!filter.matches(None));
}

#[test]
fn matching_subject_is_literal_and_keeps_accent_and_case_distinctions() {
    for (filter, subject, expected) in [
        ("factura", "Re: FACTURA", true),
        ("café", "CAFE\u{301}", true),
        ("cafe", "CAFE\u{301}", false),
        ("x", "x\u{301}", false),
        ("x\u{301}", "x\u{301} x", true),
        ("x", "x\u{301} or x", true),
        ("i", "İ", false),
        ("İ", "i", false),
        ("İ", "i\u{307}", true),
        ("ß", "ẞ", true),
        ("ß", "SS", false),
        ("ΟΣ", "ος", true),
        ("ος", "ΟΣ", true),
        ("Σ", "ς", true),
        ("a.b", "axb", false),
        ("a.b", "Re: A.B", true),
    ] {
        assert_eq!(
            SubjectFilter::parse(filter).unwrap().matches(Some(subject)),
            expected,
            "{filter:?} in {subject:?}"
        );
    }
}

#[test]
fn matching_rule_serde_refuses_shape_changes_and_duplicates_without_echoing_input() {
    for (input, code) in [
        ("{}", "missing_condition"),
        (r#"{"all_new":false}"#, "invalid_all_new"),
        (
            r#"{"all_new":true,"from":["ada@example.org"]}"#,
            "invalid_all_new",
        ),
        (
            r#"{"all_new":true,"subject_contains":"x"}"#,
            "invalid_all_new",
        ),
        (r#"{"from":[]}"#, "empty_from"),
        (
            r#"{"from":["ada@example.org","ADA@EXAMPLE.ORG"]}"#,
            "duplicate_from",
        ),
        (r#"{"from":["ada <ada@example.org>"]}"#, "not_an_address"),
        (r#"{"subject_contains":" "}"#, "blank_subject_filter"),
        (
            r#"{"from":null,"subject_contains":"x"}"#,
            "invalid_rule_shape",
        ),
        (r#"{"from":[null]}"#, "invalid_rule_shape"),
        (r#"{"all_new":null}"#, "invalid_rule_shape"),
        (r#"{"subject_contains":null}"#, "invalid_rule_shape"),
        (
            r#"{"all_new":true,"private marker":true}"#,
            "invalid_rule_shape",
        ),
        (r#"{"all_new":"private marker"}"#, "invalid_rule_shape"),
        (r#"{"all_new":false,"all_new":true}"#, "invalid_rule_shape"),
        (
            r#"{"all_new":true,"all_\u006eew":true}"#,
            "invalid_rule_shape",
        ),
        (
            r#"{"from":["ada@example.org"],"from":["eve@example.net"]}"#,
            "invalid_rule_shape",
        ),
        (
            r#"{"subject_contains":"a","subject_contains":"b"}"#,
            "invalid_rule_shape",
        ),
        ("[true]", "invalid_rule_shape"),
        ("null", "invalid_rule_shape"),
    ] {
        let error = Rule::from_json(input).unwrap_err();
        assert_eq!(error.code(), code, "{input}");
        assert_eq!(error.to_string(), code);
        let serde_error = serde_json::from_str::<Rule>(input).unwrap_err().to_string();
        assert!(serde_error.starts_with(code), "{input}: {serde_error}");
        assert!(!serde_error.contains("private marker"));
        assert!(!serde_error.contains("ada@example.org"));
    }
    assert_eq!(Rule::from_json("{").unwrap_err().code(), "invalid_json");
}

#[test]
fn matching_rule_round_trips_filter_spelling_and_enforces_sender_bound() {
    for text in [
        r#"{"all_new":true}"#,
        r#"{"from":["ADA@Example.org","eve+Test@example.net"]}"#,
        r#"{"subject_contains":"CaFé"}"#,
        r#"{"from":["ADA@Example.org"],"subject_contains":"CaFé"}"#,
    ] {
        let value: Value = serde_json::from_str(text).unwrap();
        let parsed = rule(text);
        assert_eq!(serde_json::to_value(&parsed).unwrap(), value);
        assert_eq!(serde_json::from_value::<Rule>(value).unwrap(), parsed);
    }
    let senders = (0..33)
        .map(|i| format!("sender{i}@example.net"))
        .collect::<Vec<_>>();
    for len in [32, 33] {
        let input = json!({ "from": &senders[..len] }).to_string();
        assert_eq!(
            Rule::from_json(&input)
                .map(|rule| rule.from().unwrap().len())
                .map_err(|error| error.code()),
            if len == 32 {
                Ok(32)
            } else {
                Err("too_many_from")
            }
        );
    }
}

#[test]
fn matching_one_message_needs_recipient_and_every_configured_filter() {
    let recipient = address("ada@example.org");
    let other = address("ada+news@example.org");
    let sender = address("BILLING@EXAMPLE.NET");
    let wrong = address("billing@sub.example.net");
    let recipients = [other.clone(), address("ADA@EXAMPLE.ORG")];
    let good = Message {
        recipients: &recipients,
        from: Sender::One(&sender),
        subject: Some("Re: FACTURA"),
        received: None,
    };
    let combined = rule(r#"{"from":["billing@example.net"],"subject_contains":"factura"}"#);
    assert!(matches(&combined, &recipient, good));
    assert!(!matches(
        &combined,
        &recipient,
        Message {
            recipients: &[other],
            ..good
        }
    ));
    assert!(!matches(
        &combined,
        &recipient,
        Message {
            from: Sender::One(&wrong),
            ..good
        }
    ));
    assert!(!matches(
        &combined,
        &recipient,
        Message {
            from: Sender::Unusable,
            ..good
        }
    ));
    assert!(!matches(
        &combined,
        &recipient,
        Message {
            subject: None,
            ..good
        }
    ));
    let unfiltered = Message {
        from: Sender::Unusable,
        subject: None,
        ..good
    };
    assert!(matches(&Rule::all_new(), &recipient, unfiltered));
    assert!(!matches(
        &Rule::all_new(),
        &recipient,
        Message {
            recipients: &[],
            ..unfiltered
        }
    ));
    assert!(matches(
        &rule(r#"{"subject_contains":"factura"}"#),
        &recipient,
        Message {
            from: Sender::Unusable,
            ..good
        }
    ));
    assert!(matches(
        &rule(r#"{"from":["billing@example.net"]}"#),
        &recipient,
        Message {
            subject: None,
            ..good
        }
    ));
}

#[test]
fn matching_history_serde_is_strict_at_every_level_and_rejects_bad_order() {
    for (input, code) in [
        ("[]", "empty_history"),
        ("null", "invalid_history_shape"),
        (r#"{"entries":[]}"#, "invalid_history_shape"),
        ("[null]", "invalid_history_shape"),
        (r#"[["1",0,{"all_new":true}]]"#, "invalid_history_shape"),
        (
            r#"[{"revision":"1","effective_ms":0}]"#,
            "invalid_history_shape",
        ),
        (
            r#"[{"revision":"1","effective_ms":null,"rule":{"all_new":true}}]"#,
            "invalid_history_shape",
        ),
        (
            r#"[{"revision":1,"effective_ms":0,"rule":{"all_new":true}}]"#,
            "invalid_history_shape",
        ),
        (
            r#"[{"revision":"1","effective_ms":1.5,"rule":{"all_new":true}}]"#,
            "invalid_history_shape",
        ),
        (
            r#"[{"revision":"1","effective_ms":0,"rule":null}]"#,
            "invalid_history_shape",
        ),
        (
            r#"[{"revision":"1","effective_ms":0,"rule":{"all_new":true},"private marker":0}]"#,
            "invalid_history_shape",
        ),
        (
            r#"[{"revision":"1","revision":"2","effective_ms":0,"rule":{"all_new":true}}]"#,
            "invalid_history_shape",
        ),
        (
            r#"[{"revision":"1","effective_ms":0,"effective_ms":1,"rule":{"all_new":true}}]"#,
            "invalid_history_shape",
        ),
        (
            r#"[{"revision":"1","effective_ms":0,"rule":{"all_new":false,"all_new":true}}]"#,
            "invalid_history_shape",
        ),
        (
            r#"[{"revision":"1","effective_ms":1,"rule":{"all_new":true}},{"revision":"2","effective_ms":0,"rule":{"all_new":true}}]"#,
            "unordered_history",
        ),
        (
            r#"[{"revision":"1","effective_ms":1,"rule":{"all_new":true}},{"revision":"2","effective_ms":1,"rule":{"all_new":true}}]"#,
            "unordered_history",
        ),
    ] {
        assert_eq!(
            RuleHistory::from_json(input).unwrap_err().code(),
            code,
            "{input}"
        );
        let error = serde_json::from_str::<RuleHistory>(input)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with(code), "{input}: {error}");
        assert!(!error.contains("private marker"));
    }
    assert_eq!(
        RuleHistory::from_json("[").unwrap_err().code(),
        "invalid_json"
    );
    for revision in ["", "-1", "+1", "1.0", " 1", "١", "private marker"] {
        let input = json!([{ "revision": revision, "effective_ms": 0, "rule": {"all_new": true} }]);
        let error = RuleHistory::from_json(&input.to_string()).unwrap_err();
        assert_eq!(error.code(), "invalid_revision");
        assert_eq!(error.to_string(), "invalid_revision");
    }
}

#[test]
fn matching_history_round_trips_opaque_revisions_and_enforces_entry_bound() {
    let text = r#"[{"revision":"010","effective_ms":-1,"rule":{"all_new":true}},{"revision":"9","effective_ms":0,"rule":{"from":["Ada@EXAMPLE.ORG"],"subject_contains":"Café"}},{"revision":"010","effective_ms":1,"rule":{"all_new":true}}]"#;
    let history = RuleHistory::from_json(text).unwrap();
    assert_eq!(history.entries()[0].revision(), "010");
    assert_eq!(history.entries()[0].effective_ms(), -1);
    assert!(history.entries()[0].rule().is_all_new());
    assert_eq!(serde_json::to_string(&history).unwrap(), text);
    assert_eq!(serde_json::from_str::<RuleHistory>(text).unwrap(), history);

    let entries = (0..1001)
        .map(|time| RuleEntry::new("0", time, Rule::all_new()).unwrap())
        .collect::<Vec<_>>();
    for len in [1000, 1001] {
        let input = serde_json::to_string(&entries[..len]).unwrap();
        let expected = if len == 1000 {
            Ok(1000)
        } else {
            Err("too_many_history_entries")
        };
        assert_eq!(
            RuleHistory::from_json(&input)
                .map(|history| history.entries().len())
                .map_err(|error| error.code()),
            expected
        );
        assert_eq!(
            RuleHistory::new(entries[..len].to_vec())
                .map(|history| history.entries().len())
                .map_err(|error| error.code()),
            expected
        );
    }
    assert_eq!(
        RuleHistory::new(vec![]).unwrap_err().code(),
        "empty_history"
    );
    assert_eq!(
        RuleHistory::new(vec![entries[0].clone(), entries[0].clone()])
            .unwrap_err()
            .code(),
        "unordered_history"
    );
}

#[test]
fn matching_history_requires_both_receipt_rule_and_current_rule() {
    let history = RuleHistory::from_json(
        r#"[
        {"revision":"1","effective_ms":0,"rule":{"from":["billing@example.net"]}},
        {"revision":"2","effective_ms":1000,"rule":{"subject_contains":"factura"}}
    ]"#,
    )
    .unwrap();
    let recipient = address("ada@example.org");
    let recipients = [recipient.clone()];
    let sender = address("billing@example.net");
    for (time, from, subject, expected) in [
        (None, Sender::One(&sender), Some("FACTURA"), false),
        (Some(-1), Sender::One(&sender), Some("FACTURA"), false),
        (Some(0), Sender::One(&sender), Some("FACTURA"), false),
        (Some(1), Sender::One(&sender), Some("FACTURA"), true),
        (Some(1), Sender::Unusable, Some("FACTURA"), false),
        (Some(1), Sender::One(&sender), Some("news"), false),
        (Some(1000), Sender::One(&sender), Some("FACTURA"), false),
        (Some(1001), Sender::Unusable, Some("FACTURA"), true),
    ] {
        let message = Message {
            recipients: &recipients,
            from,
            subject,
            received: time.map(|ms| Received::at(ms, Precision::Millisecond)),
        };
        assert_eq!(
            history.admits(&recipient, message),
            expected,
            "{time:?} {from:?} {subject:?}"
        );
    }
}

#[test]
fn matching_history_denies_a_range_touching_any_change_tick_and_floors_negatives() {
    let history = RuleHistory::new(vec![
        RuleEntry::new("1", -1500, Rule::all_new()).unwrap(),
        RuleEntry::new("2", 250, Rule::all_new()).unwrap(),
        RuleEntry::new("3", 500, Rule::all_new()).unwrap(),
    ])
    .unwrap();
    let recipient = address("ada@example.org");
    let recipients = [recipient.clone()];
    let message = Message {
        recipients: &recipients,
        from: Sender::Unusable,
        subject: None,
        received: None,
    };
    use Precision::{Millisecond, Second};
    for (earliest, latest, precision, expected) in [
        (-1999, -1501, Second, false),
        (-1499, -1001, Second, false),
        (-1000, -1, Second, true),
        (-1000, 0, Second, false),
        (1, 200, Second, false),
        (251, 499, Second, false),
        (501, 999, Second, false),
        (1000, 1001, Second, true),
        (249, 250, Millisecond, false),
        (250, 499, Millisecond, false),
        (249, 501, Millisecond, false),
        (251, 499, Millisecond, true),
        (501, 600, Millisecond, true),
    ] {
        let received = Received::between(earliest, latest, precision).unwrap();
        assert_eq!(
            history.admits(
                &recipient,
                Message {
                    received: Some(received),
                    ..message
                }
            ),
            expected,
            "{earliest}..={latest} {precision:?}"
        );
    }
    assert_eq!(
        Received::between(10, -1, Second).unwrap_err().code(),
        "reversed_receipt_range"
    );

    let extremes =
        RuleHistory::new(vec![RuleEntry::new("1", i64::MIN, Rule::all_new()).unwrap()]).unwrap();
    assert!(!extremes.admits(
        &recipient,
        Message {
            received: Some(Received::at(i64::MIN, Second)),
            ..message
        }
    ));
    assert!(extremes.admits(
        &recipient,
        Message {
            received: Some(Received::at(i64::MAX, Second)),
            ..message
        }
    ));
}
