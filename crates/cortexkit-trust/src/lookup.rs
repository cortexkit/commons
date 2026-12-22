use std::fmt;

use crate::document::{Cutoff, Entry};
use crate::{CatalogKind, KeyId, KeyState, Purpose, VerifiedKeyList, VerifyingKey};

#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum HistoryEvidence {
    HarnessOrPolicy {
        seq: u64,
        sha256: [u8; 32],
    },
    ModelCheckpoint {
        release: u64,
        state_hash: [u8; 32],
        snapshot_sha256: [u8; 32],
        history_sha256: [u8; 32],
    },
    CatalogRecord {
        kind: CatalogKind,
        sha256: [u8; 32],
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RefusalKind {
    UnknownKey,
    NotActive,
    Compromised,
    NoHistoryException,
    HistoryMismatch,
    PurposeMismatch,
    LocalStateDamaged,
}

impl fmt::Display for RefusalKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnknownKey => "unknown_key",
            Self::NotActive => "not_active",
            Self::Compromised => "compromised",
            Self::NoHistoryException => "no_history_exception",
            Self::HistoryMismatch => "history_mismatch",
            Self::PurposeMismatch => "purpose_mismatch",
            Self::LocalStateDamaged => "local_state_damaged",
        })
    }
}

/// A denied lookup. It contains only the requested identity, never signed text or evidence.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct Refusal {
    pub kind: RefusalKind,
    pub key: Option<KeyId>,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.kind.fmt(f)
    }
}

impl std::error::Error for Refusal {}

impl VerifiedKeyList {
    fn entry(&self, key: &KeyId) -> Result<&Entry, RefusalKind> {
        if matches!(key.purpose, Purpose::Other(_)) {
            return Err(RefusalKind::UnknownKey);
        }
        self.parsed.keys.get(key).ok_or(RefusalKind::UnknownKey)
    }

    pub fn for_new(&self, purpose: &Purpose, key_id: &str) -> Result<VerifyingKey, Refusal> {
        self.lookup(purpose, key_id, |entry| match entry.state {
            KeyState::Active => Ok(()),
            KeyState::Retired => Err(RefusalKind::NotActive),
            KeyState::Compromised => Err(RefusalKind::Compromised),
        })
    }

    /// Checks list membership only. The caller still verifies the product's signature and rules.
    pub fn for_history(
        &self,
        purpose: &Purpose,
        key_id: &str,
        evidence: &HistoryEvidence,
    ) -> Result<VerifyingKey, Refusal> {
        self.lookup(purpose, key_id, |entry| history(purpose, entry, evidence))
    }

    pub fn for_installed_peer(&self, key_id: &str) -> Result<VerifyingKey, Refusal> {
        self.lookup(&Purpose::PeerCheck, key_id, |entry| match entry.state {
            KeyState::Active | KeyState::Retired => Ok(()),
            KeyState::Compromised => Err(RefusalKind::Compromised),
        })
    }

    fn lookup(
        &self,
        purpose: &Purpose,
        key_id: &str,
        allowed: impl FnOnce(&Entry) -> Result<(), RefusalKind>,
    ) -> Result<VerifyingKey, Refusal> {
        let key = KeyId {
            purpose: purpose.clone(),
            key_id: key_id.into(),
        };
        self.entry(&key)
            .and_then(|entry| {
                allowed(entry)?;
                Ok(entry.public_key)
            })
            .map_err(|kind| Refusal {
                kind,
                key: Some(key),
            })
    }
}

fn history(
    purpose: &Purpose,
    entry: &Entry,
    evidence: &HistoryEvidence,
) -> Result<(), RefusalKind> {
    use HistoryEvidence::*;
    match (purpose, evidence) {
        (Purpose::ReleaseIndex | Purpose::DeviceRecord | Purpose::PeerCheck, _) => {
            return Err(RefusalKind::NoHistoryException)
        }
        (Purpose::HarnessVersions | Purpose::BotPolicy, HarnessOrPolicy { .. })
        | (Purpose::ModelsRelease, ModelCheckpoint { .. })
        | (Purpose::CatalogRoot | Purpose::PublisherCert, CatalogRecord { .. }) => (),
        _ => return Err(RefusalKind::PurposeMismatch),
    }
    let matched = match (
        entry
            .cutoff
            .as_ref()
            .ok_or(RefusalKind::NoHistoryException)?,
        evidence,
    ) {
        (Cutoff::Sequence { seq: a, sha256: b }, HarnessOrPolicy { seq, sha256 }) => {
            (a, b) == (seq, sha256)
        }
        (
            Cutoff::Model {
                release: a,
                state_hash: b,
                snapshot_sha256: c,
                history_sha256: d,
            },
            ModelCheckpoint {
                release,
                state_hash,
                snapshot_sha256,
                history_sha256,
            },
        ) => (a, b, c, d) == (release, state_hash, snapshot_sha256, history_sha256),
        (Cutoff::Catalog(records), CatalogRecord { kind, sha256 }) => {
            records.binary_search(&(*kind, *sha256)).is_ok()
        }
        _ => false,
    };
    matched.then_some(()).ok_or(RefusalKind::HistoryMismatch)
}
