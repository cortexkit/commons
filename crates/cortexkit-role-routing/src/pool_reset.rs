//! Display-only reset information for the accounts that could serve a request.

use std::{collections::BTreeMap, num::NonZeroU64};

use serde::{de, Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::observe::ResetsAtSource;

/// A quota or reserve refusal's snapshot. Neither time nor window is a retry hint.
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
    pub fn new(accounts: NonZeroU64) -> Self {
        Self {
            accounts,
            reset: None,
        }
    }

    pub fn with_reset(mut self, resets_at_ms: u64, limit_window: impl Into<String>) -> Self {
        self.reset = Some(Reset {
            resets_at_ms,
            limit_window: limit_window.into(),
        });
        self
    }

    pub fn accounts(&self) -> NonZeroU64 {
        self.accounts
    }

    pub fn resets_at_ms(&self) -> Option<u64> {
        self.reset.as_ref().map(|reset| reset.resets_at_ms)
    }

    pub fn limit_window(&self) -> Option<&str> {
        self.reset.as_ref().map(|reset| reset.limit_window.as_str())
    }

    /// Read the snapshot without discarding the refusal when it is malformed.
    pub fn from_detail(detail: &Map<String, Value>) -> Option<Self> {
        serde_json::from_value(detail.get("pool_reset")?.clone()).ok()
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

/// One currently blocking window (including a reserve window).
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct BlockingWindow<'a> {
    pub limit_window: &'a str,
    pub resets_at_ms: Option<u64>,
    pub resets_at_source: Option<ResetsAtSource>,
}

impl<'a> BlockingWindow<'a> {
    pub const fn new(
        limit_window: &'a str,
        resets_at_ms: Option<u64>,
        resets_at_source: Option<ResetsAtSource>,
    ) -> Self {
        Self {
            limit_window,
            resets_at_ms,
            resets_at_source,
        }
    }
}

/// An eligible sign-in's stable account identity and current blocking windows.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct EligibleAccount<'a> {
    pub account: &'a str,
    pub blocking_windows: &'a [BlockingWindow<'a>],
}

impl<'a> EligibleAccount<'a> {
    pub const fn new(account: &'a str, blocking_windows: &'a [BlockingWindow<'a>]) -> Self {
        Self {
            account,
            blocking_windows,
        }
    }
}

/// Count distinct eligible accounts and find the earliest known account reset.
/// Pass `None` when eligibility is uncertain. Exclude unusable sign-ins and
/// apply the request's routing constraints before calling this function.
pub fn build_pool_reset(eligible: Option<&[EligibleAccount<'_>]>) -> Option<PoolReset> {
    #[derive(Default)]
    struct AccountReset<'a> {
        latest: Option<(u64, &'a str)>,
        unknown: bool,
    }

    let mut by_account: BTreeMap<_, AccountReset<'_>> = BTreeMap::new();
    for entry in eligible? {
        let account = by_account.entry(entry.account).or_default();
        for window in entry.blocking_windows {
            match (window.resets_at_ms, window.resets_at_source) {
                (Some(ms), Some(source)) if source.is_stated_reset() => {
                    account.latest = account.latest.max(Some((ms, window.limit_window)));
                }
                _ => account.unknown = true,
            }
        }
    }
    let accounts = NonZeroU64::new(by_account.len().try_into().ok()?)?;
    let earliest = by_account
        .values()
        .filter(|account| !account.unknown)
        .filter_map(|account| account.latest)
        .min();
    let snapshot = PoolReset::new(accounts);
    Some(match earliest {
        Some((ms, window)) => snapshot.with_reset(ms, window),
        None => snapshot,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{account_continue::ContinueAnswer, errors::Refusal};
    use serde_json::json;

    #[test]
    fn pool_reset_rejects_malformed_objects_without_losing_the_answer() {
        for malformed in [
            json!("bad"),
            json!([1]),
            json!({}),
            json!({"accounts":0}),
            json!({"accounts":"2"}),
            json!({"accounts":2,"resets_at_ms":3}),
            json!({"accounts":2,"limit_window":"future"}),
            json!({"accounts":2,"resets_at_ms":-1,"limit_window":"short"}),
            json!({"accounts":2,"resets_at_ms":3,"limit_window":24}),
        ] {
            assert!(serde_json::from_value::<PoolReset>(malformed.clone()).is_err());
            let refusal: Refusal = serde_json::from_value(json!({
                "code":"account_pool_exhausted", "message":"limited",
                "detail":{"reset_at_ms":42,"pool_reset":malformed}
            }))
            .unwrap();
            assert_eq!(refusal.pool_reset(), None);
            assert_eq!(refusal.wait_until_ms(), Some(42));
            let hold: ContinueAnswer = serde_json::from_value(json!({
                "kind":"hold", "routing_code":"account_pool_exhausted", "detail":{},
                "until_ms":42,"pool_reset":malformed
            }))
            .unwrap();
            assert_eq!(hold.wait_until_ms(), Some(42));
            let ContinueAnswer::Hold(hold) = hold else {
                panic!("expected a hold")
            };
            assert_eq!(hold.pool_reset, None);
        }
    }

    #[test]
    fn pool_reset_display_vectors_round_trip() {
        let (_, text) = crate::vectors::FILES
            .iter()
            .find(|(name, _)| *name == "pool-reset.json")
            .unwrap();
        let wire: Value = serde_json::from_str(text).unwrap();
        for sample in wire["answers"].as_array().unwrap() {
            let refusal: Refusal = serde_json::from_value(sample["refusal"].clone()).unwrap();
            let hold: ContinueAnswer = serde_json::from_value(sample["hold"].clone()).unwrap();
            assert_eq!(serde_json::to_value(&refusal).unwrap(), sample["refusal"]);
            assert_eq!(serde_json::to_value(&hold).unwrap(), sample["hold"]);
            let ContinueAnswer::Hold(hold) = hold else {
                panic!("expected a hold")
            };
            assert_eq!(hold.pool_reset, refusal.pool_reset());
        }
        let open: PoolReset = serde_json::from_value(json!({
            "accounts":2, "resets_at_ms":500, "limit_window":"future_window", "extra":true
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(open).unwrap(),
            json!({
                "accounts":2, "resets_at_ms":500, "limit_window":"future_window"
            })
        );
    }

    #[test]
    fn pool_reset_builder_uses_the_earliest_complete_provider_reset() {
        use ResetsAtSource::{Body, Header, RetryAfter};
        const ACCOUNTS: [EligibleAccount<'_>; 6] = [
            EligibleAccount::new(
                "failed",
                &[BlockingWindow::new("weekly", Some(80), Some(Body))],
            ),
            EligibleAccount::new(
                "spare",
                &[BlockingWindow::new("short", Some(10), Some(Header))],
            ),
            EligibleAccount::new(
                "spare",
                &[BlockingWindow::new("future", Some(40), Some(Body))],
            ),
            EligibleAccount::new(
                "retry",
                &[
                    BlockingWindow::new("short", Some(20), Some(Header)),
                    BlockingWindow::new("weekly", Some(30), Some(RetryAfter)),
                ],
            ),
            EligibleAccount::new("unsourced", &[BlockingWindow::new("short", Some(15), None)]),
            EligibleAccount::new("unknown", &[BlockingWindow::new("short", None, None)]),
        ];
        let snapshot = build_pool_reset(Some(&ACCOUNTS)).unwrap();
        assert_eq!(snapshot.accounts().get(), 5);
        assert_eq!(snapshot.resets_at_ms(), Some(40));
        assert_eq!(snapshot.limit_window(), Some("future"));
        assert_eq!(
            serde_json::to_value(build_pool_reset(Some(&ACCOUNTS[3..])).unwrap()).unwrap(),
            json!({"accounts":3})
        );
        assert_eq!(build_pool_reset(None), None);
        assert_eq!(build_pool_reset(Some(&[])), None);
    }
}
