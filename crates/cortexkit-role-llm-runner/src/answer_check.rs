//! The plan's reminder for a person's message that got no answer (CONTRACT §9.42).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::capabilities;

pub const PLAN_ANSWER_CHECK: &str = "answer_check";
pub const PLAN_ANSWER_CHECK_FIELD: &str = "plan.answer_check";
/// The code of the stored reminder's host-written part.
pub const HOST_CODE: &str = "answer_check";
/// The longest reminder, in bytes of UTF-8.
pub const TEXT_MAX_BYTES: usize = 2048;
const TOOL_MAX_CHARS: usize = 128;

/// `plan.answer_check`: the tool that answers a person, and what the runner tells the
/// model once when a run ends without a successful call of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct AnswerCheck {
    /// The tool's model-facing name in this plan.
    pub tool: String,
    pub text: String,
}

impl AnswerCheck {
    /// # Errors
    /// `plan.answer_check` when a value is outside the contract's limits.
    pub fn new(tool: impl Into<String>, text: impl Into<String>) -> Result<Self, &'static str> {
        let check = Self {
            tool: tool.into(),
            text: text.into(),
        };
        if check.valid() {
            Ok(check)
        } else {
            Err(PLAN_ANSWER_CHECK_FIELD)
        }
    }

    fn valid(&self) -> bool {
        (1..=TOOL_MAX_CHARS).contains(&self.tool.len())
            && self.tool.bytes().all(|byte| byte.is_ascii_graphic())
            && self.text.len() <= TEXT_MAX_BYTES
            && !self.text.trim().is_empty()
    }
}

/// Decode the optional member from the verbatim plan. A present `null` is refused.
///
/// # Errors
/// The field to name in `invalid_params`.
pub fn plan_answer_check(plan: &Map<String, Value>) -> Result<Option<AnswerCheck>, &'static str> {
    let Some(raw) = plan.get(PLAN_ANSWER_CHECK) else {
        return Ok(None);
    };
    serde_json::from_value::<AnswerCheck>(raw.clone())
        .ok()
        .filter(AnswerCheck::valid)
        .map(Some)
        .ok_or(PLAN_ANSWER_CHECK_FIELD)
}

/// Check the declaration and the member before fetching or writing the plan.
///
/// # Errors
/// The field to name in `invalid_params`.
pub fn check_plan<S: AsRef<str>>(
    plan: &Map<String, Value>,
    declared: &[S],
) -> Result<(), &'static str> {
    if plan.contains_key(PLAN_ANSWER_CHECK)
        && !declared
            .iter()
            .any(|group| group.as_ref() == capabilities::ANSWER_CHECK)
    {
        return Err(PLAN_ANSWER_CHECK_FIELD);
    }
    plan_answer_check(plan).map(|_| ())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn read(value: Value) -> Result<Option<AnswerCheck>, &'static str> {
        plan_answer_check(json!({ "answer_check": value }).as_object().unwrap())
    }

    #[test]
    fn answer_check_reads_only_the_contracts_values() {
        assert_eq!(plan_answer_check(&Map::new()), Ok(None));
        let check = AnswerCheck::new("say", "Send your answer with `say` now.").unwrap();
        assert_eq!(read(json!(check)), Ok(Some(check)));
        assert!(read(json!({"tool": "say", "text": "x".repeat(TEXT_MAX_BYTES)})).is_ok());
        for wrong in [
            Value::Null,
            json!("say"),
            json!({"tool": "say"}),
            json!({"text": "Answer."}),
            json!({"tool": "", "text": "Answer."}),
            json!({"tool": "two words", "text": "Answer."}),
            json!({"tool": "s".repeat(129), "text": "Answer."}),
            json!({"tool": "say", "text": " \n"}),
            json!({"tool": "say", "text": "x".repeat(TEXT_MAX_BYTES + 1)}),
            json!({"tool": "say", "text": "Answer.", "times": 2}),
        ] {
            assert_eq!(read(wrong.clone()), Err(PLAN_ANSWER_CHECK_FIELD), "{wrong}");
        }
        assert!(AnswerCheck::new("say", "").is_err());
    }

    #[test]
    fn answer_check_needs_its_group() {
        let plan = json!({"answer_check": {"tool": "say", "text": "Answer."}});
        let plan = plan.as_object().unwrap();
        assert_eq!(check_plan(plan, &[capabilities::ANSWER_CHECK]), Ok(()));
        assert_eq!(
            check_plan(plan, &[capabilities::PLANS]),
            Err(PLAN_ANSWER_CHECK_FIELD)
        );
        assert_eq!(check_plan::<&str>(&Map::new(), &[]), Ok(()));
    }
}
