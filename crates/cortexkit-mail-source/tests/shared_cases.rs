//! Replays the cases that the assignment contract's owner wrote for every mail source. Facts
//! that this library never sees (the account, the folder, whether the assignment is current)
//! are answered by the source first, as `source_says_no` does here.

use cortexkit_mail_source::{
    Address, Message, Precision, Received, Rule, RuleEntry, RuleHistory, Sender, SubjectFilter,
};
use serde_json::Value;

const MATCHING: &str = include_str!("shared-cases/matching.json");
const OPTIONAL_HEADERS: &str = include_str!("shared-cases/optional-headers.json");

fn json(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn rule(value: &Value) -> Rule {
    Rule::from_json(&value.to_string()).unwrap()
}

/// The defaults with a case's own values on top.
fn facts(defaults: &Value, changes: &Value) -> Value {
    let mut facts = defaults.clone();
    for (name, value) in changes.as_object().unwrap() {
        facts[name] = value.clone();
    }
    facts
}

fn source_says_no(facts: &Value) -> bool {
    let is = |name: &str, bad: Value| facts.get(name) == Some(&bad);
    is("selected_account", false.into())
        || is("inbox", false.into())
        || is("sent", true.into())
        || is("sync_state", "stale".into())
        || is("history_missing", true.into())
}

fn admits(history: &RuleHistory, recipient: &Address, facts: &Value) -> bool {
    let recipients: Vec<_> = ["to", "cc"]
        .iter()
        .flat_map(|list| facts[*list].as_array().unwrap())
        .filter_map(|text| Address::parse(text.as_str().unwrap()).ok())
        .collect();
    let from = facts["from"]
        .as_str()
        .and_then(|text| Address::parse(text).ok());
    let precision = match facts["precision_ms"].as_i64() {
        Some(1_000) => Precision::Second,
        _ => Precision::Millisecond,
    };
    let uncertain = facts["uncertainty_ms"].as_i64().unwrap_or(0);
    let received = facts["received_at_ms"]
        .as_i64()
        .map(|ms| Received::between(ms - uncertain, ms + uncertain, precision).unwrap());
    let message = Message {
        recipients: &recipients,
        from: from.as_ref().map_or(Sender::Unusable, Sender::One),
        subject: facts["subject"].as_str(),
        received,
    };
    !source_says_no(facts) && history.admits(recipient, message)
}

#[test]
fn every_shared_matching_case_gets_the_agreed_answer() {
    let shared = json(MATCHING);
    let recipient = Address::parse(shared["address"].as_str().unwrap()).unwrap();
    for case in shared["cases"].as_array().unwrap() {
        let facts = facts(&shared["defaults"], &case[1]);
        let current = facts["current_revision"].as_str().unwrap();
        let mut entries = Vec::new();
        for entry in shared["history"].as_array().unwrap() {
            let revision = entry["revision"].as_str().unwrap();
            let effective = entry["effective_ms"].as_i64().unwrap();
            entries.push(RuleEntry::new(revision, effective, rule(&entry["rule"])).unwrap());
            if revision == current {
                break;
            }
        }
        let history = RuleHistory::new(entries).unwrap();
        assert_eq!(admits(&history, &recipient, &facts), case[2], "{}", case[0]);
    }
}

#[test]
fn a_missing_sender_or_subject_fails_only_a_rule_that_asks_for_it() {
    let shared = json(OPTIONAL_HEADERS);
    let recipient = Address::parse(shared["address"].as_str().unwrap()).unwrap();
    for case in shared["cases"].as_array().unwrap() {
        let facts = facts(&shared["defaults"], &case[2]);
        let effective = facts["effective_ms"].as_i64().unwrap();
        let entry = RuleEntry::new("1", effective, rule(&case[1])).unwrap();
        let history = RuleHistory::new(vec![entry]).unwrap();
        assert_eq!(admits(&history, &recipient, &facts), case[3], "{}", case[0]);
    }
}

#[test]
fn shared_addresses_subjects_and_refused_rules_are_judged_as_agreed() {
    let shared = json(MATCHING);
    let assigned = Address::parse(shared["address"].as_str().unwrap()).unwrap();
    for pair in shared["addresses"].as_array().unwrap() {
        let other = Address::parse(pair[0].as_str().unwrap()).unwrap();
        assert_eq!(assigned == other, pair[1], "{}", pair[0]);
    }
    for text in shared["invalid_addresses"].as_array().unwrap() {
        assert!(Address::parse(text.as_str().unwrap()).is_err(), "{text}");
    }
    for row in shared["subjects"].as_array().unwrap() {
        let filter = SubjectFilter::parse(row[1].as_str().unwrap()).unwrap();
        assert_eq!(filter.matches(row[0].as_str()), row[2], "{row}");
    }
    for refused in shared["invalid_rules"].as_array().unwrap() {
        assert!(Rule::from_json(&refused.to_string()).is_err(), "{refused}");
    }
}
