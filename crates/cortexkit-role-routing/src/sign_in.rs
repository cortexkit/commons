//! Which sign-in an attempt was sent on (§9.1.3), for the spending owner.

use serde::{Deserialize, Serialize};

/// The provider and the method of the credential that was selected for one
/// attempt. Each is absent when it wasn't known at that moment. A record without
/// either has no `sign_in` at all.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AttemptSignIn {
    /// The sign-in provider matched at the selection, never a label or an alias.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The vault's name for the credential's kind, see
    /// [`AUTH_METHODS`](crate::spellings::AUTH_METHODS). Open on read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_method: Option<String>,
}

impl AttemptSignIn {
    /// `None` when neither is known.
    pub fn known(provider: Option<String>, auth_method: Option<String>) -> Option<Self> {
        (provider.is_some() || auth_method.is_some()).then_some(Self {
            provider,
            auth_method,
        })
    }

    /// What a continuation may keep: everything, if the router was held to the
    /// same provider and the method is known, and nothing otherwise.
    pub fn for_continuation(&self, held_to_provider: Option<&str>) -> Option<Self> {
        let same = self.provider.is_some() && self.provider.as_deref() == held_to_provider;
        (same && self.auth_method.is_some()).then(|| self.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_continuation_keeps_the_sign_in_only_with_proof() {
        let known = |provider: Option<&str>, method: Option<&str>| {
            AttemptSignIn::known(provider.map(Into::into), method.map(Into::into))
        };
        let both = known(Some("example"), Some("oauth")).unwrap();
        assert_eq!(both.for_continuation(Some("example")), Some(both.clone()));
        assert_eq!(both.for_continuation(Some("other")), None);
        assert_eq!(both.for_continuation(None), None);
        let without_method = known(Some("example"), None).unwrap();
        assert_eq!(without_method.for_continuation(Some("example")), None);
        let without_provider = known(None, Some("oauth")).unwrap();
        assert_eq!(without_provider.for_continuation(None), None);
        assert_eq!(known(None, None), None);
    }

    #[cfg(feature = "test-vectors")]
    #[test]
    fn the_sample_records_read_and_write_back() {
        let sample: serde_json::Value =
            serde_json::from_str(crate::vectors::file("attempt-sign-in.json").unwrap()).unwrap();
        let attempts = sample["attempts"].as_array().unwrap();
        assert_eq!(attempts.len(), 5);
        for attempt in attempts {
            let record = &attempt["record"];
            let read: Option<AttemptSignIn> = record
                .get("sign_in")
                .map(|value| serde_json::from_value(value.clone()).unwrap());
            let held_to = attempt["continued_with_provider"].as_str();
            if let Some(continued) = attempt.get("continuation") {
                let kept = read
                    .as_ref()
                    .and_then(|sign_in| sign_in.for_continuation(held_to));
                assert_eq!(
                    kept.map(|value| serde_json::to_value(value).unwrap())
                        .as_ref(),
                    continued.get("sign_in"),
                    "{}",
                    attempt["name"]
                );
            }
            assert_eq!(
                read.map(|value| serde_json::to_value(value).unwrap())
                    .as_ref(),
                record.get("sign_in")
            );
        }
    }
}
