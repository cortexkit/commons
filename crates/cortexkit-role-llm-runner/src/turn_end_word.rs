//! Admission for the plan's display-only end-of-turn word (CONTRACT §9.27).

use serde_json::{Map, Value};

use crate::capabilities;

pub const PLAN_TURN_END_WORD: &str = "turn_end_word";
pub const PLAN_TURN_END_WORD_FIELD: &str = "plan.turn_end_word";

pub(crate) fn valid(word: &str) -> bool {
    (1..=32).contains(&word.len())
        && word.trim() == word
        && !word
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
}

/// Whether one line matches the plan's closing word (CONTRACT §9.27).
/// The caller checks that the line is in its final-text position.
pub fn is_closing_line(line: &str, word: &str) -> bool {
    let line = line.trim();
    if !valid(word) || line.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        return false;
    }
    let word = word.to_lowercase();
    let matches_word = |text: &str| {
        let text = text.to_lowercase();
        text == word || text.strip_suffix('.') == Some(word.as_str())
    };
    matches_word(line)
        || line
            .strip_prefix('§')
            .and_then(|line| line.split_once('§'))
            .is_some_and(|(number, text)| {
                !number.is_empty()
                    && number.bytes().all(|byte| byte.is_ascii_digit())
                    && matches_word(text.trim_start())
            })
}

/// Decode the optional word from the verbatim plan. A present `null` is not a word.
pub fn plan_turn_end_word(plan: &Map<String, Value>) -> Result<Option<String>, &'static str> {
    let Some(raw) = plan.get(PLAN_TURN_END_WORD) else {
        return Ok(None);
    };
    raw.as_str()
        .filter(|word| valid(word))
        .map(|word| Some(word.to_owned()))
        .ok_or(PLAN_TURN_END_WORD_FIELD)
}

/// Check the declaration and word before fetching or writing the plan.
/// An error means `invalid_params` naming `plan.turn_end_word`.
pub fn check_plan<S: AsRef<str>>(
    plan: &Map<String, Value>,
    declared: &[S],
) -> Result<(), &'static str> {
    if plan.contains_key(PLAN_TURN_END_WORD)
        && !declared
            .iter()
            .any(|group| group.as_ref() == capabilities::TURN_END_WORD)
    {
        return Err(PLAN_TURN_END_WORD_FIELD);
    }
    plan_turn_end_word(plan).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        describe::{check_describe, problem_names, DescribeProblem, Major, RoleDescribe},
        plan_view::{PlanView, System},
        send::SendRequest,
    };
    use serde_json::json;

    #[test]
    fn turn_end_word_requires_plans_and_plan_view() {
        let group = capabilities::TURN_END_WORD;
        let answer = RoleDescribe::new(
            vec![Major::new(
                crate::PROVIDES,
                crate::REQUIRED_OPS
                    .iter()
                    .chain([&crate::ops::SESSION_SEND, &crate::ops::SESSION_PLAN_VIEW])
                    .map(|op| (*op).into())
                    .collect(),
                "alpha",
            )],
            "0.10.33",
        )
        .with_session_capabilities_from("baseline");
        let check = |groups: &[&str]| {
            let reply = answer
                .clone()
                .with_capabilities(groups.iter().map(|name| (*name).into()).collect());
            check_describe(&serde_json::to_value(reply).unwrap())
        };
        assert!(check(&[group, capabilities::PLANS, capabilities::PLAN_VIEW]).is_ok());
        for (prerequisite, problem) in [
            (
                capabilities::PLANS,
                problem_names::TURN_END_WORD_WITHOUT_PLANS,
            ),
            (
                capabilities::PLAN_VIEW,
                problem_names::TURN_END_WORD_WITHOUT_PLAN_VIEW,
            ),
        ] {
            let groups: Vec<_> = [group, capabilities::PLANS, capabilities::PLAN_VIEW]
                .into_iter()
                .filter(|name| *name != prerequisite)
                .collect();
            assert_eq!(
                check(&groups).unwrap_err(),
                vec![DescribeProblem::Undecodable(problem.to_owned())]
            );
        }
    }

    #[test]
    fn turn_end_word_checks_shape_in_plan_and_reply() {
        let declared = [
            capabilities::PLANS,
            capabilities::PLAN_VIEW,
            capabilities::TURN_END_WORD,
        ];
        let view = PlanView::new(1, System::new("guidance"), vec![]);
        for word in [
            Value::Null,
            json!(42),
            json!(""),
            json!(" sent"),
            json!("sent\u{a0}"),
            json!("se\tnt"),
            json!("se\nnt"),
            json!("se\u{7f}nt"),
            json!("se\u{2028}nt"),
            json!("se\u{2029}nt"),
            json!("é".repeat(17)),
        ] {
            let plan = json!({"turn_end_word": word});
            assert_eq!(
                check_plan(plan.as_object().unwrap(), &declared),
                Err(PLAN_TURN_END_WORD_FIELD)
            );
            let mut raw = serde_json::to_value(&view).unwrap();
            raw["turn_end_word"] = word.clone();
            assert!(serde_json::from_value::<PlanView>(raw).is_err(), "{word}");
        }
        for word in ["a".to_owned(), "sent".to_owned(), "é".repeat(16)] {
            let plan = json!({"turn_end_word": word});
            assert_eq!(
                plan_turn_end_word(plan.as_object().unwrap())
                    .unwrap()
                    .as_deref(),
                Some(word.as_str())
            );
            let with_word = view.clone().with_turn_end_word(&word).unwrap();
            assert_eq!(
                serde_json::from_value::<PlanView>(serde_json::to_value(&with_word).unwrap())
                    .unwrap(),
                with_word
            );
        }
        assert_eq!(view.clone().with_turn_end_word(""), Err("turn_end_word"));
        let mut raw = serde_json::to_value(view).unwrap();
        raw["pending"] = json!({"generation": 2, "turn_end_word": "sent"});
        assert!(serde_json::from_value::<PlanView>(raw.clone()).is_err());
        raw.as_object_mut().unwrap().remove("pending");
        raw["future_word"] = json!("sent");
        assert!(serde_json::from_value::<PlanView>(raw).is_err());

        let send: SendRequest = serde_json::from_value(json!({
            "prompt": "first send", "send_id": "first", "plan": {"turn_end_word": "sent"}
        }))
        .unwrap();
        assert_eq!(send.check_plan::<&str>(&[]), Err("plan"));
        assert_eq!(
            send.check_plan(&[capabilities::PLANS]),
            Err(PLAN_TURN_END_WORD_FIELD)
        );
    }

    #[cfg(feature = "test-vectors")]
    #[test]
    fn turn_end_word_wire_samples() {
        use crate::vectors::{cases, load, round_trip};

        let file = load("turn-end-word.json");
        for case in cases(&file, "admission") {
            let name = case["name"].as_str().unwrap();
            let declared: Vec<String> = serde_json::from_value(case["declared"].clone()).unwrap();
            let send: SendRequest = serde_json::from_value(json!({
                "prompt": "first send", "send_id": "first", "plan": case["plan"]
            }))
            .unwrap();
            if case["accepted"] == true {
                send.check_plan(&declared).unwrap();
                assert_eq!(
                    plan_turn_end_word(send.plan.as_ref().unwrap())
                        .unwrap()
                        .as_deref(),
                    Some("sent"),
                    "{name}"
                );
            } else {
                let field = send.check_plan(&declared).unwrap_err();
                assert_eq!(
                    case["refusal"],
                    json!({"code": crate::errors::INVALID_PARAMS, "detail": {"field": field}}),
                    "{name}"
                );
            }
        }
        for case in cases(&file, "plan_view") {
            let name = case["name"].as_str().unwrap();
            let view = round_trip::<PlanView>(name, &case["reply"]);
            assert_eq!(
                view.turn_end_word.as_deref(),
                (name == "applied_word").then_some("sent"),
                "{name}"
            );
        }
    }
}
