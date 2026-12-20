//! Wire types for the optional `session.call_input_receipt` operation
//! (CONTRACT §9.30). The runner checks ownership on the management route and
//! looks up evidence for the attempt that dispatched the exact outer call.

use cortexkit_role_tool_provider::call::validate_call_key;
use serde::{de, de::Error as _, Deserialize, Deserializer, Serialize};

/// A lookup by exact call and send. The bound route supplies the session and
/// owner; neither belongs in the body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct CallInputReceiptRequest {
    /// The exact outer call's key, with the grammar from CONTRACT §11.3.
    pub call_key: String,
    /// The owner's opaque, non-empty send identifier, compared as received.
    pub send_id: String,
}

impl CallInputReceiptRequest {
    pub fn new(call_key: impl Into<String>, send_id: impl Into<String>) -> Self {
        Self {
            call_key: call_key.into(),
            send_id: send_id.into(),
        }
    }
}

impl<'de> Deserialize<'de> for CallInputReceiptRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            call_key: String,
            send_id: String,
        }

        let Fields { call_key, send_id } = deserialize_object(deserializer)?;
        validate_call_key(&call_key).map_err(D::Error::custom)?;
        if send_id.is_empty() {
            return Err(D::Error::custom("send_id must be non-empty"));
        }
        Ok(Self { call_key, send_id })
    }
}

/// The runner's answer for the requested pair. A malformed or unrecognized
/// answer fails decoding and does not establish that the call saw the send.
/// Use [`read_reply`] on the original response bytes before acting on `Seen`;
/// a JSON value can already have discarded duplicate fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
#[non_exhaustive]
pub enum CallInputReceiptReply {
    /// Positive evidence that the full send contributed to the final input
    /// of the model attempt that produced the dispatched call.
    Seen,
    /// No such evidence is available. The caller keeps its existing check.
    Unknown,
}

impl<'de> Deserialize<'de> for CallInputReceiptReply {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            state: String,
        }

        let Fields { state } = deserialize_object(deserializer)?;
        match state.as_str() {
            "seen" => Ok(Self::Seen),
            "unknown" => Ok(Self::Unknown),
            _ => Err(D::Error::unknown_variant(&state, &["seen", "unknown"])),
        }
    }
}

/// Read the original body of the correlated `RESPONSE` frame as exactly
/// `{"result": {"state": ...}}`. Check frame attribution and handle `ERROR`
/// frames as usual before calling this function.
///
/// This decodes the receipt directly from bytes so that neither duplicate
/// fields nor an extra error member can turn an ambiguous answer into proof.
/// A state decoded from a pre-parsed JSON value is not evidence for skipping
/// the caller's existing check.
pub fn read_reply(bytes: &[u8]) -> serde_json::Result<CallInputReceiptReply> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Success {
        result: CallInputReceiptReply,
    }

    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let Success { result } = deserialize_object(&mut deserializer)?;
    deserializer.end()?;
    Ok(result)
}

// Derived struct visitors also accept positional sequences. Both wire bodies
// require named members, including duplicate-field detection in the visitor.
fn deserialize_object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<T, D::Error> {
    use std::{fmt, marker::PhantomData};

    struct Object<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> de::Visitor<'de> for Object<T> {
        type Value = T;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("an object")
        }

        fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(de::value::MapAccessDeserializer::new(map))
        }
    }

    deserializer.deserialize_map(Object(PhantomData))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vectors;
    use serde_json::json;

    #[test]
    fn call_input_receipt_request_vectors_are_strict() {
        let file = vectors::load("call-input-receipt.json");
        for case in vectors::cases(&file, "requests") {
            let request: CallInputReceiptRequest =
                vectors::round_trip(case["name"].as_str().unwrap(), &case["request"]);
            assert_eq!(
                request.call_key,
                case["request"]["call_key"].as_str().unwrap()
            );
            assert_eq!(
                request.send_id,
                case["request"]["send_id"].as_str().unwrap()
            );
        }
        for case in vectors::cases(&file, "refused_requests") {
            serde_json::from_value::<CallInputReceiptRequest>(case["request"].clone())
                .expect_err(case["name"].as_str().unwrap());
        }
        for (len, accepted) in [(256, true), (257, false)] {
            let value = json!({"call_key": "x".repeat(len), "send_id": "s"});
            assert_eq!(
                serde_json::from_value::<CallInputReceiptRequest>(value).is_ok(),
                accepted
            );
        }
        assert!(serde_json::from_str::<CallInputReceiptRequest>(
            r#"{"call_key":"first","call_key":"second","send_id":"s"}"#
        )
        .is_err());
    }

    #[test]
    fn call_input_receipt_reply_vectors_never_treat_an_unrecognized_answer_as_seen() {
        let file = vectors::load("call-input-receipt.json");
        for (case, expected) in vectors::cases(&file, "replies")
            .iter()
            .zip([CallInputReceiptReply::Seen, CallInputReceiptReply::Unknown])
        {
            let reply: CallInputReceiptReply =
                vectors::round_trip(case["name"].as_str().unwrap(), &case["reply"]);
            assert_eq!(reply, expected);
        }
        for case in vectors::cases(&file, "refused_replies") {
            serde_json::from_value::<CallInputReceiptReply>(case["reply"].clone())
                .expect_err(case["name"].as_str().unwrap());
        }
        assert!(serde_json::from_str::<CallInputReceiptReply>(
            r#"{"state":"seen","state":"unknown"}"#
        )
        .is_err());
    }

    #[test]
    fn call_input_receipt_raw_reply_requires_one_unambiguous_result() {
        assert_eq!(
            read_reply(br#"{"result":{"state":"seen"}}"#).unwrap(),
            CallInputReceiptReply::Seen
        );
        assert_eq!(
            read_reply(br#"{"result":{"state":"unknown"}}"#).unwrap(),
            CallInputReceiptReply::Unknown
        );
        for body in [
            r#"{"result":{"state":"future","state":"seen"}}"#,
            r#"{"result":{"state":"unknown"},"result":{"state":"seen"}}"#,
            r#"{"result":{"state":"seen"},"error":{"code":"scope_owner_mismatch"}}"#,
            r#"{"result":{"state":"seen"}} {"result":{"state":"unknown"}}"#,
            r#"{"result":{"state":"future"}}"#,
            r#"{"result":{"state":"seen","payload":null}}"#,
            r#"{"result":{"state":"seen"},"payload":null}"#,
            r#"{"state":"seen"}"#,
            r#"[{"state":"seen"}]"#,
            r#"{"result":["seen"]}"#,
        ] {
            assert!(read_reply(body.as_bytes()).is_err(), "accepted {body}");
        }
    }

    #[test]
    fn call_input_receipt_raw_reply_vectors_preserve_original_bytes() {
        let file = vectors::load("call-input-receipt.json");
        for case in vectors::cases(&file, "raw_replies") {
            let expected = match case["name"].as_str().unwrap() {
                "seen" => CallInputReceiptReply::Seen,
                "unknown" => CallInputReceiptReply::Unknown,
                name => panic!("no expected state for {name}"),
            };
            assert_eq!(
                read_reply(case["body"].as_str().unwrap().as_bytes()).unwrap(),
                expected
            );
        }
        for case in vectors::cases(&file, "refused_raw_replies") {
            read_reply(case["body"].as_str().unwrap().as_bytes())
                .expect_err(case["name"].as_str().unwrap());
        }
    }
}
