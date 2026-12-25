//! Writes the records that come from here: a grant for a card, a removal, and a deny.

use cingulate_grant::{
    Decision, DenyInput, DenyPayload, DenyRowInput, GrantInput, GrantPayload, RowInput,
};
use cortexkit_fleet_records::{
    fingerprint, Cancel, Computers, Deny, Grant as GrantRecord, Record, Revoke,
};

use crate::{
    effect::draft_counts_from,
    guard::begin,
    held::{deny_computers, Held},
    state::{OwnRecord, Place},
    DenyId, Env, GrantId, Guard, MachineId, Refusal, RevokeId, Rules, State, Step,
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

/// Where a removal or a deny made on this computer counts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Scope {
    ThisComputer,
    Fleet,
}

/// What a person says "Don't allow" to.
#[derive(Clone, Debug)]
pub struct Forbid {
    pub rows: Vec<DenyRowInput>,
    pub scope: Scope,
}

impl<R: Rules> Guard<R> {
    /// For each row in draft order, the moment (Unix milliseconds) from which removals that
    /// count in a step now would leave all its actions intact. `None` if they take no action
    /// from the row now, the row is invalid, or the draft doesn't apply to this computer.
    ///
    /// This stores nothing and works without keys or while paused. Use [`crate::InEffect::denied`]
    /// separately: a deny doesn't end on its own.
    pub fn counts_from(&self, state: &State, draft: &Draft, env: &Env<'_>) -> Vec<Option<u64>> {
        if env.fleet().is_none() || !draft.computers.iter().any(|id| id == env.machine_id) {
            return vec![None; draft.rows.len()];
        }
        let Ok(issued_at_ms) = i64::try_from(env.now_ms) else {
            return vec![None; draft.rows.len()];
        };
        // The unsigned draft has no id. Use a placeholder only to validate each row.
        const DRAFT_ID: &str = "00000000000000000000000000000000";
        let payloads = draft.rows.iter().map(|row| {
            if !row.groups.is_empty() {
                return None;
            }
            grant_payload::<R>(
                Draft {
                    rows: vec![row.clone()],
                    computers: draft.computers.clone(),
                    replaces: draft.replaces.clone(),
                    expires_at_ms: draft.expires_at_ms,
                    decision: draft.decision,
                },
                DRAFT_ID.into(),
                issued_at_ms,
            )
            .ok()
        });
        draft_counts_from(&self.rules, state, env, &draft.replaces, payloads)
    }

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
        let issued_at_ms = i64::try_from(env.now_ms).map_err(|_| grant_invalid("issued_at_ms"))?;
        let id = random_id(random);
        let payload = grant_payload::<R>(draft, id.clone(), issued_at_ms)?;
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
        .map_err(|_| grant_invalid("$"))?;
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
        let id = unused_id(old, random)?;
        let record = Record::Revoke(Revoke {
            id: id.clone(),
            fleet_id: fleet_id.into(),
            issuer: R::ISSUER.into(),
            computers: scope.computers(env),
            cancels: what,
            issued_at_ms: env.now_ms,
        });
        let record = text(record.canonical_bytes().ok()).ok_or(Refusal::RemovalInvalid)?;
        let mut next = begin(old, env);
        keep_own(&mut next, record, None)?;
        Ok(self.finish(old, next, None, id, env))
    }

    /// Writes down a "Don't allow" that a person says on this computer. It counts here at
    /// once, before anybody has signed it, also while the guard is paused, and stays until its
    /// signed container is delivered.
    ///
    /// Only a lift from a device can end it, and it ends the whole deny. So give rows that a
    /// person could want back one by one in calls of their own.
    pub fn forbid(
        &self,
        old: &State,
        no: Forbid,
        env: &Env<'_>,
        random: &mut dyn FnMut(&mut [u8]),
    ) -> Result<Step<DenyId>, Refusal> {
        let fleet_id = env.fleet().ok_or(Refusal::NoCurrentFleet)?;
        let id = unused_id(old, random)?;
        let invalid = |field: &str| Refusal::DenyInvalid {
            field: field.into(),
        };
        let computers = no.scope.computers(env);
        let payload = DenyPayload::encode(DenyInput {
            deny_id: id.clone(),
            issuer: R::ISSUER.into(),
            computers: deny_computers(&computers),
            rows: no.rows,
        })
        .map_err(|refusal| invalid(&refusal.field))?;
        let record = Record::Deny(Deny {
            id: id.clone(),
            fleet_id: fleet_id.into(),
            issuer: R::ISSUER.into(),
            computers,
            payload_digest: payload.payload_digest(),
            issued_at_ms: env.now_ms,
        });
        let record = text(record.canonical_bytes().ok()).ok_or_else(|| invalid("$"))?;
        let payload = text(Some(payload.canonical_bytes().to_vec())).ok_or_else(|| invalid("$"))?;
        let mut next = begin(old, env);
        keep_own(&mut next, record, Some(payload))?;
        Ok(self.finish(old, next, None, id, env))
    }
}

fn grant_payload<R: Rules>(
    draft: Draft,
    id: GrantId,
    issued_at_ms: i64,
) -> Result<GrantPayload, Refusal> {
    GrantPayload::encode(
        GrantInput {
            grant_id: id,
            issuer: R::ISSUER.into(),
            decision: draft.decision,
            rows: draft.rows,
            computers: draft.computers,
            expires_at_ms: draft
                .expires_at_ms
                .map(i64::try_from)
                .transpose()
                .map_err(|_| grant_invalid("expires_at_ms"))?,
            replaces: draft.replaces,
        },
        issued_at_ms,
    )
    .map_err(|refusal| grant_invalid(&refusal.field))
}

fn grant_invalid(field: &str) -> Refusal {
    Refusal::GrantInvalid {
        field: field.into(),
    }
}

impl Scope {
    fn computers(self, env: &Env<'_>) -> Computers {
        match self {
            Self::ThisComputer => Computers::Listed(vec![env.machine_id.into()]),
            Self::Fleet => Computers::Fleet,
        }
    }
}

fn text(bytes: Option<Vec<u8>>) -> Option<String> {
    bytes.and_then(|bytes| String::from_utf8(bytes).ok())
}

/// Puts a record that was made here into the state, where it counts from now on.
fn keep_own(state: &mut State, record: String, payload: Option<String>) -> Result<(), Refusal> {
    let held = Held::from_own(&record, payload.as_deref())?;
    let own = OwnRecord {
        held: held.into(),
        record: record.into(),
        payload: payload.map(Into::into),
        signed: false,
    };
    state.check_room(own.held.kind(), Place::Own, own.bytes())?;
    state.own.insert(own.held.id.clone(), own);
    Ok(())
}

fn unused_id(state: &State, random: &mut dyn FnMut(&mut [u8])) -> Result<String, Refusal> {
    let id = random_id(random);
    if state.records.contains_key(id.as_str()) || state.own.contains_key(id.as_str()) {
        // Only a broken random source gets here. Going on would drop the other record.
        return Err(Refusal::RecordConflict);
    }
    Ok(id)
}

pub(crate) fn random_id(random: &mut dyn FnMut(&mut [u8])) -> String {
    let mut bytes = [0; 16];
    random(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
