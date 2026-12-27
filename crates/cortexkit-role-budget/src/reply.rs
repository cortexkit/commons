use std::{error::Error, fmt};

use serde::{de::DeserializeOwned, Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::{
    is_wire_id, present, ApprovalCard, Limits, ReleaseReply, Verdict, VerdictReply, WithdrawReply,
};

/// Decode the raw body of a `budget.verdict` reply or owner refusal.
/// A verdict of `refuse` is a successfully decoded [`Verdict::Refuse`].
pub fn decode_verdict_reply(body: &[u8]) -> Result<Verdict, ReplyDecodeError> {
    decode_reply(body)
}

/// Read the optional word alongside an `allow`. A `wait` carries no word
/// but counts as `set` when updating [`crate::LastLimits`].
pub fn decode_verdict_reply_with_limits(
    body: &[u8],
) -> Result<(Verdict, Option<Limits>), ReplyDecodeError> {
    let VerdictWithLimits { verdict, limits } = decode_reply(body)?;
    let limits = if matches!(verdict, Verdict::Allow { .. }) {
        limits
    } else {
        None
    };
    Ok((verdict, limits))
}

/// Write a `budget.verdict` result body. Supply a word only for an `allow` on a
/// route whose spender names `limits-known/v1`.
pub fn encode_verdict_reply_with_limits(
    verdict: &Verdict,
    limits: Option<&Limits>,
) -> Result<Vec<u8>, serde_json::Error> {
    if limits.is_some() && !matches!(verdict, Verdict::Allow { .. }) {
        return Err(serde::ser::Error::custom(
            "`limits` is only allowed on an `allow` verdict",
        ));
    }
    #[derive(Serialize)]
    struct ResultBody<'a> {
        result: AllowedLimits<'a>,
    }
    #[derive(Serialize)]
    struct AllowedLimits<'a> {
        #[serde(flatten)]
        verdict: &'a Verdict,
        #[serde(skip_serializing_if = "Option::is_none")]
        limits: Option<&'a Limits>,
    }
    serde_json::to_vec(&ResultBody {
        result: AllowedLimits { verdict, limits },
    })
}

#[derive(Deserialize)]
struct VerdictWithLimits {
    #[serde(flatten)]
    verdict: Verdict,
    #[serde(default, deserialize_with = "present")]
    limits: Option<Limits>,
}

/// Decode a `budget.verdict` reply or owner refusal, reading a filed Approvals card.
/// An `approval` off a card verdict, or with an invalid id, is unreadable. So is a
/// `card_expires_at_ms` on any verdict but `pending` and `ask`.
pub fn decode_verdict_reply_with_approval(body: &[u8]) -> Result<VerdictReply, ReplyDecodeError> {
    use ReplyDecodeError::Unreadable;

    let reply: VerdictReply = decode_reply(body)?;
    if let Some(approval) = &reply.approval {
        if !matches!(
            reply.verdict,
            Verdict::Pending { .. } | Verdict::Ask { .. } | Verdict::Declined { .. }
        ) {
            return Err(Unreadable(serde::de::Error::custom(
                "`approval` is only allowed on a `pending`, `ask` or `declined` verdict",
            )));
        }
        if !is_wire_id(&approval.elicitation_id) {
            return Err(Unreadable(serde::de::Error::custom(
                "`approval.elicitation_id` must be 1-128 printable ASCII characters (0x21-0x7E)",
            )));
        }
    }
    if reply.card_expires_at_ms.is_some()
        && !matches!(reply.verdict, Verdict::Pending { .. } | Verdict::Ask { .. })
    {
        return Err(Unreadable(serde::de::Error::custom(
            "`card_expires_at_ms` is only allowed on a `pending` or `ask` verdict",
        )));
    }
    Ok(reply)
}

/// Decode the raw body of a `budget.release` reply or owner refusal.
pub fn decode_release_reply(body: &[u8]) -> Result<ReleaseReply, ReplyDecodeError> {
    decode_reply(body)
}

/// Decode the raw body of a `budget.withdraw` reply or owner refusal.
pub fn decode_withdraw_reply(body: &[u8]) -> Result<WithdrawReply, ReplyDecodeError> {
    decode_reply(body)
}

/// The owner refused the request, or its reply body did not match the wire shape.
#[derive(Debug)]
#[non_exhaustive]
pub enum ReplyDecodeError {
    /// An owner refusal, distinct from a verdict about the spending limit.
    #[non_exhaustive]
    Refused {
        /// Owner refusal code. Readers may receive codes they do not recognize.
        code: String,
        /// Human-readable text, not for matching on.
        message: String,
        detail: Option<Value>,
    },
    /// Invalid JSON, envelope, or reply fields.
    Unreadable(serde_json::Error),
}

impl fmt::Display for ReplyDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused { code, message, .. } => write!(f, "{code}: {message}"),
            Self::Unreadable(error) => write!(f, "unreadable budget reply: {error}"),
        }
    }
}

impl Error for ReplyDecodeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Unreadable(error) => Some(error),
            Self::Refused { .. } => None,
        }
    }
}

#[derive(Deserialize)]
struct ReplyBody {
    #[serde(default, deserialize_with = "result_object")]
    result: Option<Map<String, Value>>,
    #[serde(flatten)]
    other: Map<String, Value>,
}

fn result_object<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Map<String, Value>>, D::Error> {
    // Only an absent `result` can be a refusal; a present null is not an object.
    Map::deserialize(deserializer).map(Some)
}

pub(super) fn read_retry_after_ms<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<i64>, D::Error> {
    // A bad pause must not turn a decision to wait into a missing verdict.
    Value::deserialize(deserializer).map(|value| value.as_i64())
}

pub(super) fn approval_object<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ApprovalCard>, D::Error> {
    // An absent approval is valid; a present approval must be an object, not null or an array.
    let members = Map::deserialize(deserializer)?;
    serde_json::from_value(Value::Object(members))
        .map(Some)
        .map_err(serde::de::Error::custom)
}

#[derive(Deserialize)]
struct RefusalBody {
    code: String,
    message: String,
    detail: Option<Value>,
}

fn decode_reply<T: DeserializeOwned>(body: &[u8]) -> Result<T, ReplyDecodeError> {
    use ReplyDecodeError::{Refused, Unreadable};

    let ReplyBody { result, other } = serde_json::from_slice(body).map_err(Unreadable)?;
    match result {
        Some(result) if other.is_empty() => {
            serde_json::from_value(Value::Object(result)).map_err(Unreadable)
        }
        Some(_) => Err(Unreadable(serde::de::Error::custom(
            "expected `result` to be the only top-level member",
        ))),
        None if other.contains_key("code") => {
            let RefusalBody {
                code,
                message,
                detail,
            } = serde_json::from_value(Value::Object(other)).map_err(Unreadable)?;
            Err(Refused {
                code,
                message,
                detail,
            })
        }
        None => Err(Unreadable(serde::de::Error::custom(
            "expected a `result` envelope or an owner refusal",
        ))),
    }
}
