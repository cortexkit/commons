//! How the plan tells the model to answer the person (CONTRACT §9.28).
//!
//! The member is display data, never model input. A declaring runner stores
//! the method of the plan in force at each model step with the assistant
//! message it writes. Readers use that stamp, never today's plan.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::capabilities;

/// The display-only method named by a plan and stamped on assistant messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReplyMethod {
    /// A message tool delivers the answer; the model's plain text is work notes.
    Say,
    /// The final plain text of the turn is the answer.
    Text,
}

/// Decodes only the JSON strings `"say"` and `"text"`. A derived enum decoder
/// would also take the map form `{"say": null}`, which no producer writes.
impl<'de> Deserialize<'de> for ReplyMethod {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match String::deserialize(deserializer)?.as_str() {
            "say" => Ok(Self::Say),
            "text" => Ok(Self::Text),
            other => Err(serde::de::Error::unknown_variant(other, &["say", "text"])),
        }
    }
}

pub const PLAN_REPLY_METHOD: &str = "reply_method";
pub const PLAN_REPLY_METHOD_FIELD: &str = "plan.reply_method";

/// Decode the optional method from the verbatim plan. A present `null` or
/// unknown value is not a valid method.
pub fn plan_reply_method(plan: &Map<String, Value>) -> Result<Option<ReplyMethod>, &'static str> {
    plan.get(PLAN_REPLY_METHOD)
        .map(ReplyMethod::deserialize)
        .transpose()
        .map_err(|_| PLAN_REPLY_METHOD_FIELD)
}

/// Check the declaration and method before fetching or writing the plan.
/// An error means `invalid_params` naming `plan.reply_method`.
pub fn check_plan<S: AsRef<str>>(
    plan: &Map<String, Value>,
    declared: &[S],
) -> Result<(), &'static str> {
    if plan.contains_key(PLAN_REPLY_METHOD)
        && !declared
            .iter()
            .any(|group| group.as_ref() == capabilities::REPLY_METHOD)
    {
        return Err(PLAN_REPLY_METHOD_FIELD);
    }
    plan_reply_method(plan).map(|_| ())
}

/// Future methods are unknown to readers, but a non-string value is malformed.
pub(crate) fn deserialize_optional<'de, D>(deserializer: D) -> Result<Option<ReplyMethod>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(
        match Option::<String>::deserialize(deserializer)?.as_deref() {
            Some("say") => Some(ReplyMethod::Say),
            Some("text") => Some(ReplyMethod::Text),
            _ => None,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        describe::{check_describe, DescribeProblem},
        display::DisplayRow,
        live::{LiveEvent, ReplyMethodChanged, RunStarted},
        plan_view::PlanView,
        read::{HeadMeta, ReadMessage, ReadRequest},
        send::SendRequest,
        vectors::{cases, load},
    };
    use serde::de::DeserializeOwned;
    use serde_json::json;

    const FILE: &str = "reply-method.json";

    #[test]
    fn reply_method_discovery_and_admission_vectors() {
        let file = load(FILE);
        let describe = &file["describe"];
        assert!(check_describe(&describe["accept"])
            .unwrap()
            .declares(capabilities::REPLY_METHOD));
        assert!(!check_describe(&describe["without_group"])
            .unwrap()
            .declares(capabilities::REPLY_METHOD));
        for key in ["without_plans", "without_plan_view"] {
            let missing = &describe[key];
            assert_eq!(
                check_describe(&missing["answer"]).unwrap_err(),
                vec![DescribeProblem::Undecodable(
                    missing["problem"].as_str().unwrap().into()
                )],
            );
        }
        for op in [
            crate::ops::SESSION_SEND,
            crate::ops::SESSION_READ,
            crate::ops::SESSION_HEAD,
            crate::ops::SESSION_PLAN_VIEW,
        ] {
            let mut answer = describe["accept"].clone();
            answer["majors"][0]["ops"]
                .as_array_mut()
                .unwrap()
                .retain(|value| value != op);
            let problems = check_describe(&answer).unwrap_err();
            assert!(
                problems.iter().any(|problem| matches!(problem,
                    DescribeProblem::GroupIncomplete { capability, op: missing }
                        if *capability == capabilities::REPLY_METHOD && *missing == op
                )),
                "{op}: {problems:?}"
            );
        }
        for case in cases(&file, "plans") {
            let plan = case["plan"].as_object().unwrap();
            let request = SendRequest::new("Forecast?", "send-7").with_plan(plan.clone());
            let declared: Vec<String> = serde_json::from_value(case["declared"].clone()).unwrap();
            match request.check_plan(&declared) {
                Ok(()) => {
                    assert_eq!(case["accepted"], true, "{}", case["name"]);
                    assert_eq!(
                        serde_json::to_value(plan_reply_method(plan).unwrap()).unwrap(),
                        case["plan"]["reply_method"]
                    );
                    assert_eq!(serde_json::to_value(request).unwrap()["plan"], case["plan"]);
                }
                Err(field) => assert_eq!(
                    json!({"code": crate::errors::INVALID_PARAMS, "detail": {"field": field}}),
                    case["refusal"],
                    "{}",
                    case["name"],
                ),
            }
        }
    }

    fn encoded<T: Serialize + DeserializeOwned>(input: &Value) -> Value {
        serde_json::to_value(serde_json::from_value::<T>(input.clone()).unwrap()).unwrap()
    }

    fn round_trip<T: Serialize + DeserializeOwned>(case: &Value, key: &str) {
        assert_eq!(
            encoded::<T>(&case[key]),
            *case.get("encoded").unwrap_or(&case[key]),
            "{}",
            case["name"],
        );
    }

    #[test]
    fn reply_method_reader_vectors() {
        let file = load(FILE);
        for case in cases(&file, "display_rows") {
            round_trip::<DisplayRow>(case, "row");
        }
        for case in cases(&file, "heads") {
            round_trip::<HeadMeta>(case, "answer");
            let head: HeadMeta = serde_json::from_value(case["answer"].clone()).unwrap();
            assert!(head.snapshot_consistent(), "{}", case["name"]);
        }
        for case in cases(&file, "inconsistent_heads") {
            let head: HeadMeta = serde_json::from_value(case["answer"].clone()).unwrap();
            assert!(!head.snapshot_consistent(), "{}", case["name"]);
        }
        for case in cases(&file, "read_requests") {
            round_trip::<ReadRequest>(case, "request");
            let request: ReadRequest = serde_json::from_value(case["request"].clone()).unwrap();
            assert_eq!(
                json!(request.include_reply_method),
                case["include_reply_method"]
            );
            assert_eq!(
                request.check_reply_method(&[capabilities::REPLY_METHOD]),
                Ok(())
            );
            match request.check_reply_method(&[capabilities::PLANS]) {
                Err(field) => assert_eq!(
                    json!({"code": crate::errors::INVALID_PARAMS, "detail": {"field": field}}),
                    case["undeclared_refusal"],
                ),
                Ok(()) => assert!(case.get("undeclared_refusal").is_none()),
            }
        }
        for case in cases(&file, "read_entries") {
            round_trip::<ReadMessage>(case, "entry");
        }
        for case in cases(&file, "plan_view") {
            round_trip::<PlanView>(case, "reply");
        }
        for group in ["run_started", "reply_method_changed"] {
            for case in cases(&file, group) {
                round_trip::<LiveEvent>(case, "event");
                let event = LiveEvent::decode_strict(&case["event"]).unwrap();
                assert_eq!(event.type_name(), group);
                assert_eq!(
                    serde_json::to_value(event).unwrap(),
                    *case.get("encoded").unwrap_or(&case["event"])
                );
            }
        }
    }

    #[test]
    fn reply_method_reader_fields_tolerate_future_strings_not_wrong_types() {
        fn check<T: Serialize + DeserializeOwned>(mut base: Value, field: &str) {
            assert!(base.get(field).is_none());
            let expect = encoded::<T>(&base);
            for value in [Value::Null, json!("future-method")] {
                base[field] = value;
                assert_eq!(encoded::<T>(&base), expect, "{field}");
            }
            for value in [json!(17), json!({}), json!(["say"]), json!(false)] {
                base[field] = value;
                assert!(serde_json::from_value::<T>(base.clone()).is_err(), "{base}");
            }
        }
        let file = load(FILE);
        check::<DisplayRow>(file["display_rows"][2]["row"].clone(), "reply_method");
        check::<RunStarted>(file["run_started"][1]["event"].clone(), "reply_method");
        check::<HeadMeta>(file["heads"][1]["answer"].clone(), "last_run_reply_method");
        check::<ReadMessage>(file["read_entries"][1]["entry"].clone(), "reply_method");
        check::<PlanView>(file["plan_view"][1]["reply"].clone(), "reply_method");

        for malformed in [
            json!({"type":"reply_method_changed"}),
            json!({"type":"reply_method_changed", "reply_method": 17}),
        ] {
            assert!(LiveEvent::decode_strict(&malformed).is_err());
            assert_eq!(
                serde_json::from_value::<LiveEvent>(malformed).unwrap(),
                LiveEvent::DisplayReset
            );
        }
        assert_eq!(
            serde_json::to_value(ReplyMethodChanged::new(None)).unwrap(),
            json!({"reply_method":null})
        );
    }
}
