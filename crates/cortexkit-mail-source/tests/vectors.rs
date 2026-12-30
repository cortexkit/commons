use std::{fs, path::Path};

use cortexkit_mail_source::{
    vectors::{CASES_JSON, SHA256SUMS},
    Address, Message, Precision, Received, Rule, RuleHistory, Sender, SubjectFilter,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Deserialize, Serialize)]
struct Case {
    name: String,
    input: Input,
    expected: Value,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
enum Input {
    Address {
        address: String,
    },
    Subject {
        filter: String,
        subject: Option<String>,
    },
    Rule {
        json: String,
    },
    Admit {
        history: String,
        recipient: String,
        recipients: Vec<String>,
        from: Option<String>,
        subject: Option<String>,
        received: Option<Bounds>,
    },
}

#[derive(Debug, Deserialize, Serialize)]
struct Bounds {
    earliest_ms: i64,
    latest_ms: i64,
    precision: SamplePrecision,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum SamplePrecision {
    Millisecond,
    Second,
}

impl Input {
    fn evaluate(&self) -> Result<Value, &'static str> {
        Ok(match self {
            Self::Address { address } => {
                let address = Address::parse(address).map_err(|error| error.code())?;
                json!({"key": address.key(), "spelling": address.as_str()})
            }
            Self::Subject { filter, subject } => {
                let filter = SubjectFilter::parse(filter).map_err(|error| error.code())?;
                json!(filter.matches(subject.as_deref()))
            }
            Self::Rule { json: input } => {
                let rule = Rule::from_json(input).map_err(|error| error.code())?;
                serde_json::to_value(rule).unwrap()
            }
            Self::Admit {
                history,
                recipient,
                recipients,
                from,
                subject,
                received,
            } => {
                let history = RuleHistory::from_json(history).map_err(|error| error.code())?;
                let recipient = Address::parse(recipient).map_err(|error| error.code())?;
                let recipients = recipients
                    .iter()
                    .map(|recipient| Address::parse(recipient).map_err(|error| error.code()))
                    .collect::<Result<Vec<_>, _>>()?;
                let from = from
                    .as_deref()
                    .map(Address::parse)
                    .transpose()
                    .map_err(|error| error.code())?;
                let received = received
                    .as_ref()
                    .map(|bounds| {
                        Received::between(
                            bounds.earliest_ms,
                            bounds.latest_ms,
                            match bounds.precision {
                                SamplePrecision::Millisecond => Precision::Millisecond,
                                SamplePrecision::Second => Precision::Second,
                            },
                        )
                    })
                    .transpose()
                    .map_err(|error| error.code())?;
                json!(history.admits(
                    &recipient,
                    Message {
                        recipients: &recipients,
                        from: from.as_ref().map_or(Sender::Unusable, Sender::One),
                        subject: subject.as_deref(),
                        received,
                    },
                ))
            }
        })
    }
}

fn answer(input: &Input) -> Value {
    input
        .evaluate()
        .unwrap_or_else(|code| json!({"error": code}))
}

#[test]
fn mail_matching_vectors_replay_every_recorded_answer() {
    let cases: Vec<Case> = serde_json::from_str(CASES_JSON).unwrap();
    let mut names = std::collections::BTreeSet::new();
    let inputs = sample_inputs();
    assert_eq!(cases.len(), inputs.len());
    for (case, (name, input)) in cases.iter().zip(inputs) {
        assert!(names.insert(case.name.as_str()), "duplicate {}", case.name);
        assert_eq!(case.name, name);
        assert_eq!(
            serde_json::to_value(&case.input).unwrap(),
            serde_json::to_value(input).unwrap(),
            "{name}"
        );
        assert_eq!(answer(&case.input), case.expected, "{}", case.name);
    }
    assert_eq!(
        SHA256SUMS
            .lines()
            .filter_map(|line| line.split_once("  ").map(|(_, file)| file))
            .collect::<Vec<_>>(),
        ["README.md", "cases.json"]
    );
}

#[test]
#[ignore = "rewrites the cross-language sample file on request"]
fn record_mail_matching_vectors() {
    let cases = sample_inputs()
        .into_iter()
        .map(|(name, input)| Case {
            name: name.to_owned(),
            expected: answer(&input),
            input,
        })
        .collect::<Vec<_>>();
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("test-vectors/mail-matching-v1/cases.json");
    fs::write(path, serde_json::to_string_pretty(&cases).unwrap() + "\n").unwrap();
}

fn sample_inputs() -> Vec<(&'static str, Input)> {
    let mut cases = Vec::new();
    for (name, address) in [
        ("address_preserves_case_and_tag", "Ada.L+News@Example.ORG"),
        (
            "address_does_not_extract_display_name",
            "Ada <ada@example.org>",
        ),
        ("address_does_not_rewrite_unicode", "ada@éxample.org"),
        ("address_does_not_accept_patterns", "a*@example.org"),
    ] {
        cases.push((
            name,
            Input::Address {
                address: address.into(),
            },
        ));
    }
    for (name, filter, subject) in [
        (
            "subject_matches_literal_after_lowercase",
            "factura",
            Some("Re: FACTURA"),
        ),
        (
            "subject_matches_canonical_equivalence",
            "café",
            Some("cafe\u{301}"),
        ),
        (
            "subject_keeps_composable_accents",
            "cafe",
            Some("cafe\u{301}"),
        ),
        ("subject_keeps_noncomposable_marks", "x", Some("x\u{301}")),
        (
            "subject_can_match_after_marked_candidate",
            "x",
            Some("x\u{301} x"),
        ),
        ("subject_keeps_dotted_i", "i", Some("İ")),
        ("subject_matches_lowercase_dotted_i", "i\u{307}", Some("İ")),
        ("subject_sharp_s_is_not_ss", "STRASSE", Some("Straße")),
        ("subject_lowercases_capital_sharp_s", "ß", Some("ẞ")),
        ("subject_matches_final_sigma_in_capitals", "ος", Some("ΟΣ")),
        ("subject_matches_capitals_in_final_sigma", "ΟΣ", Some("ος")),
        ("subject_has_no_regex", "a.b", Some("axb")),
        ("subject_missing_is_not_a_match", "x", None),
    ] {
        cases.push((
            name,
            Input::Subject {
                filter: filter.into(),
                subject: subject.map(str::to_owned),
            },
        ));
    }
    for (name, json) in [
        (
            "rule_round_trips_spelling",
            r#"{"from":["Ada@Example.ORG"],"subject_contains":"Café"}"#,
        ),
        (
            "rule_rejects_duplicate_members",
            r#"{"all_new":false,"all_new":true}"#,
        ),
        (
            "rule_rejects_duplicate_address_keys",
            r#"{"from":["Ada@example.org","ada@EXAMPLE.ORG"]}"#,
        ),
        (
            "rule_rejects_null_filter",
            r#"{"from":null,"subject_contains":"notice"}"#,
        ),
    ] {
        cases.push((name, Input::Rule { json: json.into() }));
    }

    let history = r#"[{"revision":"09","effective_ms":-1500,"rule":{"from":["sender@example.net"]}},{"revision":"1","effective_ms":500,"rule":{"subject_contains":"factura"}}]"#;
    for (name, recipient, from, subject, received) in [
        (
            "history_requires_both_rules",
            "Ada@example.org",
            Some("SENDER@example.net"),
            Some("Re: FACTURA"),
            Some((0, 0, SamplePrecision::Millisecond)),
        ),
        (
            "history_cannot_use_current_rule_alone",
            "Ada@example.org",
            None,
            Some("Re: FACTURA"),
            Some((0, 0, SamplePrecision::Millisecond)),
        ),
        (
            "history_cannot_use_receipt_rule_alone",
            "Ada@example.org",
            Some("sender@example.net"),
            None,
            Some((0, 0, SamplePrecision::Millisecond)),
        ),
        (
            "history_needs_the_whole_recipient",
            "ada+tag@example.org",
            Some("sender@example.net"),
            Some("FACTURA"),
            Some((0, 0, SamplePrecision::Millisecond)),
        ),
        (
            "history_missing_receipt",
            "Ada@example.org",
            Some("sender@example.net"),
            Some("FACTURA"),
            None,
        ),
        (
            "history_negative_floor",
            "Ada@example.org",
            Some("sender@example.net"),
            Some("FACTURA"),
            Some((-1000, -1, SamplePrecision::Second)),
        ),
        (
            "history_change_second_starts_before_raw_change",
            "Ada@example.org",
            Some("sender@example.net"),
            Some("FACTURA"),
            Some((10, 10, SamplePrecision::Second)),
        ),
        (
            "history_rejects_straddling_change",
            "Ada@example.org",
            Some("sender@example.net"),
            Some("FACTURA"),
            Some((499, 501, SamplePrecision::Millisecond)),
        ),
        (
            "history_rejects_range_touching_change_at_endpoint",
            "Ada@example.org",
            Some("sender@example.net"),
            Some("FACTURA"),
            Some((499, 500, SamplePrecision::Millisecond)),
        ),
        (
            "history_accepts_range_inside_current_rule",
            "Ada@example.org",
            None,
            Some("FACTURA"),
            Some((501, 550, SamplePrecision::Millisecond)),
        ),
        (
            "history_rejects_reversed_range",
            "Ada@example.org",
            None,
            Some("FACTURA"),
            Some((550, 501, SamplePrecision::Millisecond)),
        ),
    ] {
        cases.push((
            name,
            Input::Admit {
                history: history.into(),
                recipient: recipient.into(),
                recipients: vec!["other@example.net".into(), "ADA@example.org".into()],
                from: from.map(str::to_owned),
                subject: subject.map(str::to_owned),
                received: received.map(|(earliest_ms, latest_ms, precision)| Bounds {
                    earliest_ms,
                    latest_ms,
                    precision,
                }),
            },
        ));
    }
    cases
}
