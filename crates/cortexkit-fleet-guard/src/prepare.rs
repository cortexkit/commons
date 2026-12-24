//! Writes the two records that come from here: a grant for a card, and a removal.

use cingulate_grant::{Decision, GrantInput, GrantPayload, RowInput};
use cortexkit_fleet_records::{
    fingerprint, Cancel, Computers, Grant as GrantRecord, Record, Revoke,
};

use crate::{
    held::Held, state::OwnRemoval, Env, GrantId, Guard, MachineId, Refusal, RevokeId, Rules, State,
    Step,
};

/// How long a prepared grant can be delivered: the longest that a verifier allows.
pub(crate) const DELIVERY_WINDOW_MS: u64 = 7 * 24 * 60 * 60 * 1_000;

/// What a new card asks for.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Draft {
    pub rows: Vec<RowInput>,
    /// Every computer that the card names.
    pub computers: Vec<MachineId>,
    /// Grants that the new one takes the place of, on each computer where it counts.
    pub replaces: Vec<GrantId>,
    pub expires_at_ms: Option<u64>,
    pub decision: Decision,
}

impl Draft {
    /// A draft without an expiry that allows a use.
    pub fn new(rows: Vec<RowInput>, computers: Vec<MachineId>, replaces: Vec<GrantId>) -> Self {
        Self {
            rows,
            computers,
            replaces,
            expires_at_ms: None,
            decision: Decision::Use,
        }
    }
}

/// The bytes of a grant that nobody has approved yet.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct Prepared {
    pub id: GrantId,
    /// SHA-256 of `record`, the digest that the device signs.
    pub digest: String,
    /// The canonical `fleet-grant/v1` record.
    pub record: Vec<u8>,
    /// The canonical payload that belongs to it.
    pub payload: Vec<u8>,
}

/// Where a removal made on this computer counts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Scope {
    ThisComputer,
    Fleet,
}

impl<R: Rules> Guard<R> {
    /// Builds the bytes for a card. Stores nothing: the grant exists once a device has signed
    /// it and it's delivered like any other.
    pub fn prepare(
        &self,
        draft: Draft,
        env: &Env<'_>,
        random: &mut dyn FnMut(&mut [u8]),
    ) -> Result<Prepared, Refusal> {
        let fleet_id = env.fleet().ok_or(Refusal::NoCurrentFleet)?;
        if draft.rows.iter().any(|row| !row.groups.is_empty()) {
            return Err(Refusal::VocabularyUnknown);
        }
        let invalid = |field: &str| Refusal::GrantInvalid {
            field: field.into(),
        };
        let issued_at_ms = i64::try_from(env.now_ms).map_err(|_| invalid("issued_at_ms"))?;
        let id = random_id(random);
        let payload = GrantPayload::encode(
            GrantInput {
                grant_id: id.clone(),
                issuer: R::ISSUER.into(),
                decision: draft.decision,
                rows: draft.rows,
                computers: draft.computers,
                expires_at_ms: draft
                    .expires_at_ms
                    .map(i64::try_from)
                    .transpose()
                    .map_err(|_| invalid("expires_at_ms"))?,
                replaces: draft.replaces,
            },
            issued_at_ms,
        )
        .map_err(|refusal| invalid(&refusal.field))?;
        let record = Record::Grant(GrantRecord {
            id: id.clone(),
            fleet_id: fleet_id.into(),
            issuer: R::ISSUER.into(),
            computers: Computers::Listed(payload.computers().to_vec()),
            payload_digest: payload.payload_digest(),
            issued_at_ms: env.now_ms,
            deliver_until_ms: env.now_ms.saturating_add(DELIVERY_WINDOW_MS),
        })
        .canonical_bytes()
        .map_err(|_| invalid("$"))?;
        Ok(Prepared {
            id,
            digest: fingerprint(&record),
            record,
            payload: payload.canonical_bytes().to_vec(),
        })
    }

    /// Takes permissions away. It counts here at once, before anybody has signed it, and
    /// stays until its signed container is delivered.
    pub fn remove(
        &self,
        old: &State,
        what: Vec<Cancel>,
        scope: Scope,
        env: &Env<'_>,
        random: &mut dyn FnMut(&mut [u8]),
    ) -> Result<Step<RevokeId>, Refusal> {
        let fleet_id = env.fleet().ok_or(Refusal::NoCurrentFleet)?;
        let id = random_id(random);
        if old.records.contains_key(id.as_str()) || old.own.contains_key(id.as_str()) {
            // Only a broken random source gets here. Going on would drop the other record.
            return Err(Refusal::RecordConflict);
        }
        let record = Record::Revoke(Revoke {
            id: id.clone(),
            fleet_id: fleet_id.into(),
            issuer: R::ISSUER.into(),
            computers: match scope {
                Scope::ThisComputer => Computers::Listed(vec![env.machine_id.into()]),
                Scope::Fleet => Computers::Fleet,
            },
            cancels: what,
            issued_at_ms: env.now_ms,
        })
        .canonical_bytes()
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or(Refusal::RemovalInvalid)?;
        old.check_room(true, true, record.len())?;
        let held = Held::from_record(&record)?;
        let mut next = old.clone();
        next.own.insert(
            held.id.clone(),
            OwnRemoval {
                held: held.into(),
                record: record.into(),
                signed: false,
            },
        );
        Ok(self.finish(old, next, None, id, env))
    }
}

pub(crate) fn random_id(random: &mut dyn FnMut(&mut [u8])) -> String {
    let mut bytes = [0; 16];
    random(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
