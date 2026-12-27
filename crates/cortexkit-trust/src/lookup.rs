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

    /// Every key that may sign something new for this purpose, for a signature that
    /// doesn't name its key. Empty when there is none, and for a purpose that this
    /// version doesn't know. A list seldom has more than one, and two while a new key
    /// takes over.
    pub fn active(&self, purpose: &Purpose) -> impl Iterator<Item = (&KeyId, VerifyingKey)> {
        let known = !matches!(purpose, Purpose::Other(_));
        let purpose = purpose.clone();
        self.parsed
            .keys
            .iter()
            .filter(move |(id, entry)| {
                known && id.purpose == purpose && entry.state == KeyState::Active
            })
            .map(|(id, entry)| (id, entry.public_key))
    }

    /// Every key that may prove a list of releases which this computer checked and kept
    /// while its key was active. A retired key still proves the programs that are
    /// installed already; it must not admit a list from outside, see [`Self::active`].
    pub fn release_index_for_kept(&self) -> impl Iterator<Item = (&KeyId, VerifyingKey)> {
        self.parsed
            .keys
            .iter()
            .filter(|(id, entry)| {
                id.purpose == Purpose::ReleaseIndex
                    && matches!(entry.state, KeyState::Active | KeyState::Retired)
            })
            .map(|(id, entry)| (id, entry.public_key))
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

    /// The key for new publisher certificates, with its ID. A version 1 certificate
    /// doesn't name its issuer, and a list never has more than one active one.
    pub fn publisher_for_new(&self) -> Result<(&KeyId, VerifyingKey), Refusal> {
        let mut refusal = RefusalKind::UnknownKey;
        for (id, entry) in self.publishers() {
            if entry.state == KeyState::Active {
                return Ok((id, entry.public_key));
            }
            refusal = RefusalKind::NotActive;
        }
        Err(Refusal {
            kind: refusal,
            key: None,
        })
    }

    /// The closed issuer of exactly one old publisher certificate, found by the
    /// digest that the list keeps for it (see [`CatalogKind::PublisherCert`]).
    ///
    /// Checks list membership only. The caller still verifies the certificate's
    /// signature with the returned key, and must not admit anything new with it.
    pub fn publisher_for_history(
        &self,
        sha256: &[u8; 32],
    ) -> Result<(&KeyId, VerifyingKey), Refusal> {
        let evidence = HistoryEvidence::CatalogRecord {
            kind: CatalogKind::PublisherCert,
            sha256: *sha256,
        };
        let mut refusal = RefusalKind::UnknownKey;
        let mut found = None;
        for (id, entry) in self.publishers() {
            match history(&id.purpose, entry, &evidence) {
                // One signature has one issuer, so a digest that two keys claim proves neither.
                Ok(()) if found.is_some() => {
                    return Err(Refusal {
                        kind: RefusalKind::HistoryMismatch,
                        key: None,
                    })
                }
                Ok(()) => found = Some((id, entry.public_key)),
                Err(RefusalKind::NoHistoryException) if refusal == RefusalKind::HistoryMismatch => {
                }
                Err(kind) => refusal = kind,
            }
        }
        found.ok_or(Refusal {
            kind: refusal,
            key: None,
        })
    }

    fn publishers(&self) -> impl Iterator<Item = (&KeyId, &Entry)> {
        self.parsed
            .keys
            .iter()
            .filter(|(id, _)| id.purpose == Purpose::PublisherCert)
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
        (
            Purpose::ReleaseIndex
            | Purpose::DeviceRecord
            | Purpose::PeerCheck
            | Purpose::AccountKey,
            _,
        ) => return Err(RefusalKind::NoHistoryException),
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
