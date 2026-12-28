//! Display-only reset information supplied by `routing/v1`.

use std::num::NonZeroU64;

use serde::{de, Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

/// Kept in wire agreement with `routing/v1` without a dependency on its types.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PoolReset {
    accounts: NonZeroU64,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    reset: Option<Reset>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Reset {
    resets_at_ms: u64,
    limit_window: String,
}

impl PoolReset {
    pub fn accounts(&self) -> NonZeroU64 {
        self.accounts
    }

    pub fn resets_at_ms(&self) -> Option<u64> {
        self.reset.as_ref().map(|reset| reset.resets_at_ms)
    }

    pub fn limit_window(&self) -> Option<&str> {
        self.reset.as_ref().map(|reset| reset.limit_window.as_str())
    }

    /// A missing or malformed routing snapshot does not discard the answer.
    pub fn from_answer(answer: &Value) -> Option<Self> {
        serde_json::from_value(answer.get("pool_reset")?.clone()).ok()
    }
}

impl<'de> Deserialize<'de> for PoolReset {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let members = Map::<String, Value>::deserialize(deserializer)?;
        let accounts = members
            .get("accounts")
            .and_then(Value::as_u64)
            .and_then(NonZeroU64::new)
            .ok_or_else(|| de::Error::custom("pool_reset.accounts must be a positive integer"))?;
        let reset = match (
            members.get("resets_at_ms").filter(|value| !value.is_null()),
            members.get("limit_window").filter(|value| !value.is_null()),
        ) {
            (None, None) => None,
            (Some(Value::Number(ms)), Some(Value::String(window))) if ms.is_u64() => Some(Reset {
                resets_at_ms: ms.as_u64().unwrap(),
                limit_window: window.clone(),
            }),
            _ => {
                return Err(de::Error::custom(
                    "pool_reset requires a reset time and window together",
                ))
            }
        };
        Ok(Self { accounts, reset })
    }
}

pub(crate) fn deserialize_optional<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<PoolReset>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(deserializer)?).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        awaits::RunAwaits, errors::AccountSelectionDetail, read::LastRunError, run::RunError,
    };
    use serde_json::json;

    #[test]
    fn pool_reset_display_vectors_round_trip() {
        let wire = crate::vectors::load("pool-reset.json");
        for example in wire["answers"].as_array().unwrap() {
            let refusal: AccountSelectionDetail =
                crate::vectors::round_trip("refusal", &example["refusal"]["detail"]);
            let error: RunError = crate::vectors::round_trip("run error", &example["error"]);
            let last: LastRunError =
                crate::vectors::round_trip("last run error", &example["last_run_error"]);
            let awaits: RunAwaits = crate::vectors::round_trip("awaits", &example["awaits"]);
            let send_awaits: RunAwaits =
                crate::vectors::round_trip("send_awaits", &example["send_awaits"]);
            assert_eq!(last, LastRunError::from(&error));
            assert_eq!(refusal.pool_reset, error.pool_reset);
            assert_eq!(awaits.pool_reset, error.pool_reset);
            assert_eq!(send_awaits.pool_reset, error.pool_reset);
        }
    }

    #[test]
    fn pool_reset_malformed_member_does_not_discard_other_fields() {
        let malformed = json!({"accounts":2,"resets_at_ms":10});
        let error: RunError = serde_json::from_value(json!({
            "class":"transient","message":"limited","provider_code":"account_limit_exhausted",
            "retry_after_secs":5.0,"resets_at_ms":42,"pool_reset":malformed
        }))
        .unwrap();
        let last: LastRunError = serde_json::from_value(json!({
            "class":"transient","provider_code":"account_limit_exhausted",
            "retry_after_secs":5.0,"resets_at_ms":42,"pool_reset":malformed
        }))
        .unwrap();
        let waits: RunAwaits = serde_json::from_value(json!({
            "party":"runner","since_ms":1,"next_ms":5,"pool_reset":malformed
        }))
        .unwrap();
        let refusal: AccountSelectionDetail = serde_json::from_value(json!({
            "routing_code":"account_pool_exhausted","class":"transient",
            "retry_after_s":5,"pool_reset":malformed
        }))
        .unwrap();
        assert_eq!(error.pool_reset, None);
        assert_eq!(error.resets_at_ms, Some(42));
        assert_eq!(last, LastRunError::from(&error));
        assert_eq!(waits.pool_reset, None);
        assert_eq!(waits.next_ms, Some(5));
        assert_eq!(refusal.pool_reset, None);
        assert_eq!(refusal.retry_after_s, Some(5));
        assert!(serde_json::from_value::<PoolReset>(malformed).is_err());
    }
}
