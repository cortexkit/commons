//! Wire types for the read-only, discovery-gated `route.pool_block` operation.
//! The provider authorizes the bound caller and checks the full set of
//! selectable paths. A negative answer is not permission to run.

use std::{collections::BTreeMap, fmt, num::NonZeroU64};

use serde::{de, Deserializer, Serialize};
use serde_json::value::RawValue;

use crate::{errors::Refusal, wire::ReplyShapeError};

/// A provider/model pair in routing names. The calling identity is never a
/// request member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct PoolBlockRequest {
    pub provider: String,
    pub model: String,
}

impl PoolBlockRequest {
    /// Build params from nonblank routing names. The provider validates them
    /// with [`parse_pool_block_request`].
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
        }
    }
}

/// Whether existing evidence proves a quota block on every selectable path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct PoolBlockAnswer {
    blocked: bool,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    reset: Option<PoolBlockReset>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_after_secs: Option<NonZeroU64>,
}

/// When the first blocked path opens again, as the provider says it. For showing to
/// a person: only [`PoolBlockAnswer::retry_after_secs`] says when to ask again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct PoolBlockReset {
    /// `five_hour` or `seven_day`. More words can follow, so show the time alone for
    /// one that you don't know.
    pub limit_window: String,
    /// Unix ms.
    pub resets_at_ms: u64,
}

impl PoolBlockReset {
    pub fn new(limit_window: impl Into<String>, resets_at_ms: u64) -> Self {
        Self {
            limit_window: limit_window.into(),
            resets_at_ms,
        }
    }
}

impl PoolBlockAnswer {
    /// All selectable paths are blocked. The optional delay is until the
    /// next check, not a promised reset.
    pub fn blocked(retry_after_secs: Option<NonZeroU64>) -> Self {
        Self {
            blocked: true,
            reset: None,
            retry_after_secs,
        }
    }

    /// [`Self::blocked`] with the reset, for a runner. Never send it to Agent
    /// Coordination, whose reader may refuse the answer.
    pub fn blocked_until(reset: PoolBlockReset, retry_after_secs: Option<NonZeroU64>) -> Self {
        Self {
            reset: Some(reset),
            ..Self::blocked(retry_after_secs)
        }
    }

    /// There is no proof of a universal block. Normal admission still applies.
    pub fn no_proof() -> Self {
        Self {
            blocked: false,
            reset: None,
            retry_after_secs: None,
        }
    }

    pub fn is_blocked(&self) -> bool {
        self.blocked
    }

    pub fn retry_after_secs(&self) -> Option<NonZeroU64> {
        self.retry_after_secs
    }

    /// Only an answer to a runner has it.
    pub fn reset(&self) -> Option<&PoolBlockReset> {
        self.reset.as_ref()
    }
}

/// Decode the raw `params` object, before a JSON map can discard duplicates.
/// This checks shape only; the provider checks the authenticated binding.
pub fn parse_pool_block_request(params: &[u8]) -> Result<PoolBlockRequest, Refusal> {
    let raw = serde_json::from_slice::<&RawValue>(params)
        .map_err(|error| Refusal::invalid_request("params", error.to_string()))?;
    let mut fields = unique_object(raw).map_err(|error| match error {
        ObjectError::NotObject => Refusal::invalid_request("params", "params must be an object"),
        ObjectError::Json(error) => Refusal::invalid_request("params", error.to_string()),
        ObjectError::Duplicate(field) => Refusal::invalid_request(field, "duplicate member"),
    })?;
    let provider = fields.remove("provider");
    let model = fields.remove("model");
    if let Some((field, _)) = fields.into_iter().next() {
        return Err(Refusal::invalid_request(field, "unknown member"));
    }
    Ok(PoolBlockRequest::new(
        parse_name("provider", provider)?,
        parse_name("model", model)?,
    ))
}

fn parse_name(field: &str, raw: Option<&RawValue>) -> Result<String, Refusal> {
    raw.and_then(|raw| serde_json::from_str::<String>(raw.get()).ok())
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| Refusal::invalid_request(field, "expected a nonblank string"))
}

/// Read a raw `RESPONSE` body, requiring the exact envelope and result shape.
/// A malformed reply returns an error, never a no-proof answer.
pub fn read_pool_block_reply(bytes: &[u8]) -> Result<PoolBlockAnswer, ReplyShapeError> {
    let raw = serde_json::from_slice::<&RawValue>(bytes)
        .map_err(|error| ReplyShapeError::NotJson(error.to_string()))?;
    let mut envelope = unique_object(raw).map_err(|error| match error {
        ObjectError::NotObject => ReplyShapeError::Bare,
        ObjectError::Json(error) => ReplyShapeError::NotJson(error.to_string()),
        ObjectError::Duplicate(field) => ReplyShapeError::ExtraKeys(vec![field]),
    })?;
    let result = envelope
        .remove(crate::wire::RESULT_KEY)
        .ok_or(ReplyShapeError::Bare)?;
    if !envelope.is_empty() {
        return Err(ReplyShapeError::ExtraKeys(envelope.into_keys().collect()));
    }
    let mut fields = unique_object(result).map_err(|error| {
        ReplyShapeError::BadAnswer(match error {
            ObjectError::NotObject => "result must be an object".into(),
            ObjectError::Json(error) => error.to_string(),
            ObjectError::Duplicate(field) => format!("duplicate result member {field:?}"),
        })
    })?;
    let blocked = fields.remove("blocked");
    let retry = fields.remove("retry_after_secs");
    let reset = read_reset(fields.remove("limit_window"), fields.remove("resets_at_ms"))?;
    if let Some((field, _)) = fields.into_iter().next() {
        return Err(ReplyShapeError::BadAnswer(format!(
            "unknown result member {field:?}"
        )));
    }
    match (blocked.map(RawValue::get), retry) {
        (Some("true"), retry) => {
            let retry = retry
                .map(|raw| serde_json::from_str::<NonZeroU64>(raw.get()))
                .transpose()
                .map_err(|_| {
                    ReplyShapeError::BadAnswer("retry_after_secs must be a positive integer".into())
                })?;
            Ok(PoolBlockAnswer {
                reset,
                ..PoolBlockAnswer::blocked(retry)
            })
        }
        (Some("false"), _) if reset.is_some() => Err(ReplyShapeError::BadAnswer(
            "a reset is only allowed when blocked is true".into(),
        )),
        (Some("false"), None) => Ok(PoolBlockAnswer::no_proof()),
        (Some("false"), Some(_)) => Err(ReplyShapeError::BadAnswer(
            "retry_after_secs is only allowed when blocked is true".into(),
        )),
        _ => Err(ReplyShapeError::BadAnswer(
            "blocked must be a boolean".into(),
        )),
    }
}

fn read_reset(
    limit_window: Option<&RawValue>,
    resets_at_ms: Option<&RawValue>,
) -> Result<Option<PoolBlockReset>, ReplyShapeError> {
    let bad = |what: &str| ReplyShapeError::BadAnswer(what.into());
    let (window, at) = match (limit_window, resets_at_ms) {
        (None, None) => return Ok(None),
        (Some(window), Some(at)) => (window, at),
        _ => return Err(bad("limit_window and resets_at_ms belong together")),
    };
    let window = serde_json::from_str::<String>(window.get())
        .ok()
        .filter(|window| !window.trim().is_empty())
        .ok_or_else(|| bad("limit_window must be a nonblank string"))?;
    let at = serde_json::from_str::<u64>(at.get())
        .map_err(|_| bad("resets_at_ms must be a time in Unix milliseconds"))?;
    Ok(Some(PoolBlockReset::new(window, at)))
}

enum ObjectError {
    NotObject,
    Json(serde_json::Error),
    Duplicate(String),
}

fn unique_object(raw: &RawValue) -> Result<BTreeMap<String, &RawValue>, ObjectError> {
    if !raw.get().starts_with('{') {
        return Err(ObjectError::NotObject);
    }

    // Keep each member raw so a nested object (the result) can be checked
    // for duplicate keys before decoding its fields.
    struct Entries;
    impl<'de> de::Visitor<'de> for Entries {
        type Value = Vec<(String, &'de RawValue)>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("an object")
        }

        fn visit_map<M: de::MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut entries = Vec::new();
            while let Some(entry) = map.next_entry()? {
                entries.push(entry);
            }
            Ok(entries)
        }
    }

    let entries = serde_json::Deserializer::from_str(raw.get())
        .deserialize_map(Entries)
        .map_err(ObjectError::Json)?;
    let mut fields = BTreeMap::new();
    for (field, value) in entries {
        match fields.entry(field) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(value);
            }
            std::collections::btree_map::Entry::Occupied(slot) => {
                return Err(ObjectError::Duplicate(slot.key().clone()));
            }
        }
    }
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{capabilities, describe, errors::RefusalCode, ops, wire};

    #[test]
    fn pool_block_params_use_only_routing_names() {
        let params = br#"{"provider":"example","model":"model-a"}"#;
        let request = PoolBlockRequest::new("example", "model-a");
        assert_eq!(parse_pool_block_request(params), Ok(request.clone()));
        assert_eq!(serde_json::to_vec(&request).unwrap(), params);
        assert_eq!(
            parse_pool_block_request(br#"{ "model":"model-a", "provider":" Example " }"#),
            Ok(PoolBlockRequest::new(" Example ", "model-a"))
        );
    }

    #[test]
    fn pool_block_params_refuse_invalid_members_before_normalizing_json() {
        for (input, field) in [
            ("", "params"),
            ("null", "params"),
            (r#"["example","model-a"]"#, "params"),
            (r#"{"provider":"example","model":"model-a"}{}"#, "params"),
            (r#"{"provider":"example","model":"model-a",}"#, "params"),
            (r#"{"model":"model-a"}"#, "provider"),
            (r#"{"provider":"example"}"#, "model"),
            (r#"{"provider":null,"model":"model-a"}"#, "provider"),
            (r#"{"provider":"example","model":7}"#, "model"),
            (r#"{"provider":"","model":"model-a"}"#, "provider"),
            (r#"{"provider":"example","model":"\t\u2003"}"#, "model"),
            (
                r#"{"provider":"example","model":"model-a","caller":null}"#,
                "caller",
            ),
            (
                r#"{"provider":"example","provider":"example","model":"model-a"}"#,
                "provider",
            ),
            (
                r#"{"provider":"example","model":"model-a","mo\u0064el":"model-b"}"#,
                "model",
            ),
        ] {
            let refusal = parse_pool_block_request(input.as_bytes()).unwrap_err();
            assert_eq!(refusal.code, RefusalCode::InvalidRequest, "{input}");
            assert_eq!(refusal.detail["field"], field, "{input}");
        }
    }

    #[test]
    fn pool_block_replies_round_trip_only_the_three_allowed_shapes() {
        for (body, blocked, delay) in [
            (r#"{"result":{"blocked":false}}"#, false, None),
            (r#"{"result":{"blocked":true}}"#, true, None),
            (
                r#"{"result":{"blocked":true,"retry_after_secs":900}}"#,
                true,
                NonZeroU64::new(900),
            ),
            (
                r#"{"result":{"blocked":true,"retry_after_secs":18446744073709551615}}"#,
                true,
                NonZeroU64::new(u64::MAX),
            ),
        ] {
            let answer = read_pool_block_reply(body.as_bytes()).unwrap();
            assert_eq!(answer.is_blocked(), blocked);
            assert_eq!(answer.retry_after_secs(), delay);
            let built = if blocked {
                PoolBlockAnswer::blocked(delay)
            } else {
                PoolBlockAnswer::no_proof()
            };
            assert_eq!(wire::reply_body(&built).unwrap(), body.as_bytes());
        }
    }

    #[test]
    fn pool_block_replies_to_a_runner_can_say_when_the_quota_opens_again() {
        let retry = NonZeroU64::new(900);
        for (body, reset, retry) in [
            (
                r#"{"result":{"blocked":true,"limit_window":"five_hour","resets_at_ms":1790000003000,"retry_after_secs":900}}"#,
                PoolBlockReset::new("five_hour", 1_790_000_003_000),
                retry,
            ),
            // A word from a later version is kept.
            (
                r#"{"result":{"blocked":true,"limit_window":"monthly","resets_at_ms":1790000003000}}"#,
                PoolBlockReset::new("monthly", 1_790_000_003_000),
                None,
            ),
        ] {
            let answer = read_pool_block_reply(body.as_bytes()).unwrap();
            assert_eq!(answer.reset(), Some(&reset));
            let built = PoolBlockAnswer::blocked_until(reset, retry);
            assert_eq!(answer, built);
            assert_eq!(wire::reply_body(&built).unwrap(), body.as_bytes());
        }
        for result in [
            r#""blocked":true,"limit_window":"five_hour""#,
            r#""blocked":true,"resets_at_ms":1790000003000"#,
            r#""blocked":true,"limit_window":null,"resets_at_ms":null"#,
            r#""blocked":true,"limit_window":" ","resets_at_ms":1790000003000"#,
            r#""blocked":true,"limit_window":"five_hour","resets_at_ms":-1"#,
            r#""blocked":false,"limit_window":"five_hour","resets_at_ms":1790000003000"#,
        ] {
            let body = format!(r#"{{"result":{{{result}}}}}"#);
            assert!(read_pool_block_reply(body.as_bytes()).is_err(), "{body}");
        }
    }

    #[test]
    fn pool_block_replies_refuse_malformed_envelopes_and_results() {
        for body in [
            "",
            "null",
            r#"{"blocked":true}"#,
            r#"[{"result":{"blocked":false}}]"#,
            r#"{"result":{"blocked":false}}{}"#,
            r#"{"result":{"blocked":false},"result":{"blocked":false}}"#,
            r#"{"result":{"blocked":false},"res\u0075lt":{"blocked":true}}"#,
            r#"{"result":null}"#,
            r#"{"result":[true]}"#,
            r#"{"result":{}}"#,
            r#"{"result":{"blocked":null}}"#,
            r#"{"result":{"blocked":"true"}}"#,
            r#"{"result":{"blocked":false,"blocked":true}}"#,
            r#"{"result":{"blocked":true,"retry_after_secs":1,"retry_after_secs":2}}"#,
            r#"{"result":{"blocked":true,"account_id":"synthetic"}}"#,
            r#"{"result":{"blocked":false,"retry_after_secs":1}}"#,
            r#"{"result":{"blocked":false,"retry_after_secs":null}}"#,
            r#"{"result":{"blocked":true,"retry_after_secs":null}}"#,
            r#"{"result":{"blocked":true,"retry_after_secs":0}}"#,
            r#"{"result":{"blocked":true,"retry_after_secs":-1}}"#,
            r#"{"result":{"blocked":true,"retry_after_secs":1.0}}"#,
            r#"{"result":{"blocked":true,"retry_after_secs":"1"}}"#,
            r#"{"result":{"blocked":true,"retry_after_secs":18446744073709551616}}"#,
            r#"{"code":"account_not_authorized","message":"refused","detail":{}}"#,
        ] {
            assert!(read_pool_block_reply(body.as_bytes()).is_err(), "{body}");
        }
        assert_eq!(
            read_pool_block_reply(br#"{"result":{"blocked":false},"id":1,"meta":null}"#),
            Err(ReplyShapeError::ExtraKeys(vec!["id".into(), "meta".into()]))
        );
    }

    #[test]
    fn pool_block_discovery_pairs_operation_and_group_in_both_directions() {
        let mut describe = describe::RoleDescribe::new(vec![], false);
        assert!(!describe.serves_pool_block());
        assert_eq!(describe::check_describe(&describe), Ok(()));
        assert!(capabilities::KNOWN.contains(&capabilities::POOL_BLOCK));

        let mismatch = Err(describe::DescribeProblem::OpGroupMismatch {
            group: capabilities::POOL_BLOCK,
        });
        describe.ops.push(ops::ROUTE_POOL_BLOCK.into());
        assert_eq!(describe::check_describe(&describe), mismatch);
        describe = describe.with_capability(capabilities::POOL_BLOCK);
        assert!(describe.serves_pool_block());
        assert_eq!(describe::check_describe(&describe), Ok(()));
        describe.ops.pop();
        assert_eq!(describe::check_describe(&describe), mismatch);
    }
}
