//! What a stored reply's plan said about its end-of-turn word (CONTRACT §9.32).
//!
//! A runner declaring `turn_end_stamp` stores it with every assistant message
//! that a run writes, beside the reply method. A reader that hides the closing
//! line (§9.27) uses the stamp of the reply, never the word of today's plan.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::turn_end_word::valid;

/// The word of the plan that a reply was written under, or that the plan had
/// none. On the wire a string or `null`; an absent member is a third answer,
/// "not known", which [`Option::None`] stands for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TurnEndStamp {
    /// The plan had no word, so no line of the reply only ends its turn.
    NoWord,
    /// The word, exactly as the plan has it.
    Word(String),
}

impl TurnEndStamp {
    /// What `plan` says. An error names the malformed member, as
    /// [`crate::turn_end_word::check_plan`] does.
    pub fn of_plan(plan: &Map<String, Value>) -> Result<Self, &'static str> {
        crate::turn_end_word::plan_turn_end_word(plan)
            .map(|word| word.map_or(Self::NoWord, Self::Word))
    }

    /// The word, or `None` when the plan had none.
    pub fn word(&self) -> Option<&str> {
        match self {
            Self::NoWord => None,
            Self::Word(word) => Some(word),
        }
    }
}

impl Serialize for TurnEndStamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.word().serialize(serializer)
    }
}

/// Refuses a string that no plan may carry as its word (§9.27).
///
/// Decoding goes through [`Value`], not `Option`: serde reads a required member
/// that is missing as `None` when its type asks for an option, and "not known"
/// would become "no word".
impl<'de> Deserialize<'de> for TurnEndStamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Value::deserialize(deserializer)? {
            Value::Null => Ok(Self::NoWord),
            Value::String(word) if valid(&word) => Ok(Self::Word(word)),
            _ => Err(serde::de::Error::custom("not a valid end-of-turn word")),
        }
    }
}

/// For a member that may be absent. A string that can't be a word reads as not
/// known, so that one bad stamp doesn't cost a reader its whole page.
pub(crate) fn deserialize_optional<'de, D>(
    deserializer: D,
) -> Result<Option<TurnEndStamp>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(match Option::<String>::deserialize(deserializer)? {
        None => Some(TurnEndStamp::NoWord),
        Some(word) => valid(&word).then_some(TurnEndStamp::Word(word)),
    })
}

/// What the plan in force on a session says about how its replies reach the
/// person and how they end (`plan_reply` on `session.head`, CONTRACT §9.32). It
/// says nothing about a stored reply, which has stamps of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct PlanReply {
    /// Absent when the plan names no method.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::reply_method::deserialize_optional"
    )]
    pub reply_method: Option<crate::reply_method::ReplyMethod>,
    /// `null` when the plan has no word. A declaring runner always names it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_optional"
    )]
    pub turn_end_word: Option<TurnEndStamp>,
}

impl PlanReply {
    /// What `plan` says. An error names the malformed member.
    pub fn of_plan(plan: &Map<String, Value>) -> Result<Self, &'static str> {
        Ok(Self {
            reply_method: crate::reply_method::plan_reply_method(plan)?,
            turn_end_word: Some(TurnEndStamp::of_plan(plan)?),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capabilities,
        describe::{check_describe, DescribeProblem},
        display::DisplayRow,
        harness_move::EntryFacts,
        live::{LiveEvent, RunStarted},
        read::{HeadMeta, ReadMessage, ReadRequest},
        vectors::{cases, load},
    };
    use serde::de::DeserializeOwned;
    use serde_json::json;

    const FILE: &str = "turn-end-stamp.json";

    #[test]
    fn turn_end_stamp_discovery_vectors() {
        let file = load(FILE);
        let accepted = check_describe(&file["describe"]["accept"]).unwrap();
        assert!(accepted.declares(capabilities::TURN_END_STAMP));
        for case in cases(&file["describe"], "refused") {
            assert_eq!(
                check_describe(&case["answer"]).unwrap_err(),
                vec![DescribeProblem::Undecodable(
                    case["problem"].as_str().unwrap().into()
                )],
            );
        }
    }

    #[test]
    fn a_plan_with_and_without_a_word() {
        for case in cases(&load(FILE), "plans") {
            let plan = case["plan"].as_object().unwrap();
            let reply = PlanReply::of_plan(plan).unwrap();
            assert_eq!(json!(reply), case["plan_reply"], "{}", case["name"]);
            assert_eq!(
                json!(TurnEndStamp::of_plan(plan).unwrap()),
                case["plan_reply"]["turn_end_word"]
            );
        }
        let malformed = json!({"turn_end_word": " sent"});
        assert_eq!(
            PlanReply::of_plan(malformed.as_object().unwrap()),
            Err("plan.turn_end_word")
        );
    }

    fn round_trip<T: Serialize + DeserializeOwned>(case: &Value, key: &str) {
        let decoded: T = serde_json::from_value(case[key].clone()).unwrap();
        assert_eq!(json!(decoded), case[key], "{}", case["name"]);
    }

    #[test]
    fn turn_end_stamp_reader_vectors() {
        let file = load(FILE);
        for case in cases(&file, "display_rows") {
            round_trip::<DisplayRow>(case, "row");
        }
        for case in cases(&file, "read_entries") {
            round_trip::<ReadMessage>(case, "entry");
        }
        for case in cases(&file, "heads") {
            round_trip::<HeadMeta>(case, "answer");
            let head: HeadMeta = serde_json::from_value(case["answer"].clone()).unwrap();
            assert!(head.snapshot_consistent(), "{}", case["name"]);
        }
        for case in cases(&file, "events") {
            round_trip::<LiveEvent>(case, "event");
            let event = LiveEvent::decode_strict(&case["event"]).unwrap();
            assert_eq!(event.type_name(), case["event"]["type"].as_str().unwrap());
        }
        for case in cases(&file, "read_requests") {
            round_trip::<ReadRequest>(case, "request");
            let request: ReadRequest = serde_json::from_value(case["request"].clone()).unwrap();
            let declared = [capabilities::TURN_END_STAMP];
            assert_eq!(request.check_turn_end_word(&declared), Ok(()));
            // The word on the plan says nothing about a stamp on the reply.
            let refused = request.check_turn_end_word(&[capabilities::TURN_END_WORD]);
            let field = refused.err().map(Value::from).unwrap_or_default();
            assert_eq!(field, case["undeclared_field"], "{}", case["name"]);
        }
    }

    /// Absent, `null` and a word are three answers, and a malformed one is no
    /// word. The words themselves are checked with the plan.
    #[test]
    fn a_reader_tells_no_word_from_not_known() {
        fn check<T: Serialize + DeserializeOwned>(base: &Value, at: &str) {
            let read = |value: Option<Value>| {
                let mut wire = base.clone();
                let object = match at {
                    "" => &mut wire,
                    member => &mut wire[member],
                };
                object.as_object_mut().unwrap().remove("turn_end_word");
                if let Some(value) = value {
                    object["turn_end_word"] = value;
                }
                serde_json::from_value::<T>(wire).map(|decoded| {
                    let mut wire = json!(decoded);
                    let object = match at {
                        "" => &mut wire,
                        member => &mut wire[member],
                    };
                    object.as_object_mut().unwrap().remove("turn_end_word")
                })
            };
            assert_eq!(read(None).unwrap(), None);
            assert_eq!(read(Some(Value::Null)).unwrap(), Some(Value::Null));
            assert_eq!(read(Some(json!("done"))).unwrap(), Some(json!("done")));
            for malformed in [json!(""), json!(" sent"), json!("s".repeat(33))] {
                assert_eq!(read(Some(malformed)).unwrap(), None);
            }
            for malformed in [json!(1), json!(["sent"]), json!({"word": "sent"})] {
                assert!(read(Some(malformed)).is_err());
            }
        }
        let file = load(FILE);
        check::<DisplayRow>(&file["display_rows"][0]["row"], "");
        // A move takes the read row's facts along.
        for stamp in [Value::Null, json!("done")] {
            let row = ReadMessage::new(1, "m", Value::Null)
                .with_turn_end_word(serde_json::from_value(stamp.clone()).unwrap());
            let facts = json!(EntryFacts::from_read(row).unwrap());
            assert_eq!(facts, json!({"turn_end_word": stamp}));
            let moved: EntryFacts = serde_json::from_value(facts).unwrap();
            assert_eq!(json!(moved.turn_end_word), stamp);
        }
        check::<ReadMessage>(&file["read_entries"][0]["entry"], "");
        check::<RunStarted>(&file["events"][0]["event"], "");
        check::<HeadMeta>(&file["heads"][0]["answer"], "plan_reply");

        for malformed in [
            json!({"type": "turn_end_word_changed"}),
            json!({"type": "turn_end_word_changed", "turn_end_word": 1}),
            json!({"type": "turn_end_word_changed", "turn_end_word": ""}),
        ] {
            assert!(LiveEvent::decode_strict(&malformed).is_err());
        }
    }
}
