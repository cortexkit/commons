//! Computer-signed answers to fleet records. Results aren't permission records.

use std::collections::{btree_map::Entry, BTreeMap};

use serde::{Deserialize, Serialize};

use crate::{
    crypto,
    record::{hex, machine_id, present, MAX_SIGNED_INTEGER},
    verify::{wrap, Decoded, CLOCK_SKEW_MS},
    KeyBook, Record, Refusal, SignError,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum State {
    Applied,
    AppliedOverridden,
    Waiting,
    Refused,
    Expired,
    Removed,
    Superseded,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultRecord {
    pub fleet_id: String,
    pub record_id: String,
    pub record_digest: String,
    pub machine_id: String,
    pub guard: String,
    pub state: State,
    /// Required with [`State::Waiting`]: `signer_unknown`, `guard_unavailable`,
    /// `deny_unknown` when a lift names a deny that isn't here yet, or `needs_check` when
    /// a grant was signed by a tap and this computer asks for a signature with the
    /// device's first key. This crate can't tell which kind of record a result answers.
    /// A reader that gets `deny_unknown` for anything but a lift, or `needs_check` for
    /// anything but a grant, treats it like an unknown reason and refuses the result.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub superseded_by: Option<String>,
    pub revision: u64,
    pub at_ms: u64,
}

impl ResultRecord {
    /// Signs the result with a callback that holds the Ed25519 key.
    pub fn sign_with<E>(
        &self,
        signer: impl FnOnce(&[u8]) -> Result<[u8; 64], E>,
    ) -> Result<Vec<u8>, SignError<E>> {
        sign(self, signer)
    }

    pub(crate) fn valid(&self) -> bool {
        let reason = match self.state {
            State::Refused => true,
            // The result doesn't carry the kind of the record it answers, so its reader
            // checks that `deny_unknown` answers a lift and `needs_check` a grant.
            State::Waiting => matches!(
                self.reason.as_deref(),
                Some("signer_unknown" | "guard_unavailable" | "deny_unknown" | "needs_check")
            ),
            State::Superseded => self
                .reason
                .as_deref()
                .is_none_or(|code| code == "generation_conflict"),
            _ => self.reason.is_none(),
        };
        let superseded_by = self
            .superseded_by
            .as_ref()
            .is_none_or(|id| self.state == State::Superseded && hex(id, 32));
        reason
            && superseded_by
            && hex(&self.record_id, 32)
            && hex(&self.record_digest, 64)
            && machine_id(&self.machine_id)
            && self.at_ms <= MAX_SIGNED_INTEGER
            && self.revision <= MAX_SIGNED_INTEGER
    }
}

/// Expected fleet, reporting slot and record binding for a result.
pub struct ResultContext<'a> {
    pub fleet_id: &'a str,
    pub machine_id: &'a str,
    /// The record's issuer module, reported in the signed result as `guard`.
    pub expected_guard: &'a str,
    pub now_ms: u64,
    pub keys: &'a dyn KeyBook,
    pub record_id: &'a str,
    pub record_digest: &'a str,
}

/// Signs a result using the vault's Ed25519 signer callback.
pub fn sign<E>(
    result: &ResultRecord,
    signer: impl FnOnce(&[u8]) -> Result<[u8; 64], E>,
) -> Result<Vec<u8>, SignError<E>> {
    let canonical = Record::Result(result.clone())
        .canonical_bytes()
        .map_err(SignError::Record)?;
    let signature = signer(&canonical).map_err(SignError::Signer)?;
    wrap(&canonical, None, &signature, None, None).map_err(SignError::Record)
}

/// Verifies a result from the key bound to its reporting machine.
pub fn verify(container: &[u8], context: &ResultContext<'_>) -> Result<ResultRecord, Refusal> {
    let Decoded {
        record,
        bytes,
        signature,
        ..
    } = Decoded::from_bytes(container)?;
    let Record::Result(result) = record else {
        return Err(Refusal::KindUnexpected);
    };
    if result.fleet_id != context.fleet_id {
        return Err(Refusal::FleetMismatch);
    }
    let keys = context.keys.computer(&result.machine_id);
    if keys.is_empty() {
        return Err(Refusal::SignerUnknown);
    }
    if !crypto::verify_computer(&keys, bytes, &signature) {
        return Err(Refusal::SignatureInvalid);
    }
    if result.at_ms > context.now_ms.saturating_add(CLOCK_SKEW_MS) {
        return Err(Refusal::IssuedInFuture);
    }
    if context.record_id != result.record_id
        || context.record_digest != result.record_digest
        || context.machine_id != result.machine_id
        || context.expected_guard != result.guard
    {
        return Err(Refusal::ResultMismatch);
    }
    Ok(result)
}

/// Retains the highest verified revision per `(record_id, machine_id)`.
/// At equal revisions the greater SHA-256 of the canonical result bytes wins.
pub fn latest(
    results: impl IntoIterator<Item = ResultRecord>,
) -> BTreeMap<(String, String), ResultRecord> {
    let mut latest = BTreeMap::<_, ResultRecord>::new();
    for result in results {
        match latest.entry((result.record_id.clone(), result.machine_id.clone())) {
            Entry::Vacant(entry) => {
                entry.insert(result);
            }
            Entry::Occupied(mut entry) if result.revision > entry.get().revision => {
                entry.insert(result);
            }
            Entry::Occupied(mut entry) if result.revision == entry.get().revision => {
                let incoming = Record::Result(result.clone()).canonical_digest().ok();
                let existing = Record::Result(entry.get().clone()).canonical_digest().ok();
                if incoming > existing {
                    entry.insert(result);
                }
            }
            Entry::Occupied(_) => {}
        }
    }
    latest
}
