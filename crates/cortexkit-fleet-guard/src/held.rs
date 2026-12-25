//! What a delivered container says, read from its bytes.

use std::sync::Arc;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use cingulate_grant::{DenyComputers, DenyPayload, DenyRecordFacts, GrantPayload, RecordFacts};
use cortexkit_fleet_records::{
    self as records, fingerprint, Cancel, Computers, DenyLift, DeviceKey, KeyBook, Kind, Record,
    Refusal as WireRefusal, Signer, MAX_CONTAINER_BYTES,
};
use serde::Deserialize;
use serde_json::value::RawValue;

use crate::{prepare::DELIVERY_WINDOW_MS, state::Place, Env, Refusal};

/// The kinds that the guard takes in, in the order in which it hands them back.
pub(crate) const KINDS: &[Kind] = &[Kind::Revoke, Kind::Deny, Kind::DenyLift, Kind::Grant];

// How far ahead `cortexkit-fleet-records` lets a record be dated: a removal and a deny, and
// every other record.
const MAX_AHEAD_OF_A_NO_MS: u64 = 48 * 60 * 60 * 1_000;
const MAX_AHEAD_MS: u64 = 5 * 60 * 1_000;

/// The codes of `DenyPayload::decode` that say that the payload isn't the record's own. Any
/// other code, also one that a later version of that crate adds, means that the payload
/// belongs to the record and that only this version can't read it.
const NOT_ITS_PAYLOAD: &[&str] = &[
    "payload_too_large",
    "invalid_json",
    "payload_not_canonical",
    "payload_digest_mismatch",
    "deny_id_mismatch",
    "issuer_mismatch",
    "computers_mismatch",
];

/// A grant that a module is asked about: the signed payload, already checked against its record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Grant {
    id: String,
    digest: String,
    issued_at_ms: u64,
    pub(crate) deliver_until_ms: u64,
    payload: GrantPayload,
    /// `<kind>:<id>` of each row's subject, the form that a removal names.
    pub(crate) subjects: Vec<String>,
}

impl Grant {
    pub fn id(&self) -> &str {
        &self.id
    }
    /// SHA-256 of the record's bytes. Together with the id it names one exact record.
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn issued_at_ms(&self) -> u64 {
        self.issued_at_ms
    }
    /// Rows, decision, computers, expiry and replaced grants as the person signed them.
    pub fn payload(&self) -> &GrantPayload {
        &self.payload
    }

    pub(crate) fn expires_at_ms(&self) -> Option<u64> {
        // The payload's decoder accepts no negative time.
        self.payload.expires_at_ms().map(i64::unsigned_abs)
    }

    /// Whether a key that arrives now could still make the grant count: it has to be proven
    /// within its delivery time, and that time must not be longer than a verifier allows.
    pub(crate) fn provable(&self, now_ms: u64) -> bool {
        now_ms <= self.deliver_until_ms && !self.window_too_long()
    }

    pub(crate) fn window_too_long(&self) -> bool {
        self.deliver_until_ms > self.issued_at_ms.saturating_add(DELIVERY_WINDOW_MS)
    }

    /// This version has no vocabulary of action groups, so it can't tell what such a row allows.
    pub(crate) fn has_groups(&self) -> bool {
        self.payload
            .rows()
            .iter()
            .any(|row| !row.groups().is_empty())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Body {
    Grant(Box<Grant>),
    Removal(Vec<Cancel>),
    Deny(Box<Deny>),
    Lift(DenyLift),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Deny {
    pub record: records::Deny,
    /// `None` for an unread deny: this version can't tell what it forbids. The stored state
    /// doesn't say so, it only has the payload's text. So every load reads it anew, and a
    /// module that was updated meanwhile may be able to.
    pub payload: Option<DenyPayload>,
}

/// The facts of one record. They say nothing about its signature.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Held {
    pub id: Arc<str>,
    pub digest: String,
    pub fleet_id: String,
    pub computers: Computers,
    pub issued_at_ms: u64,
    pub body: Body,
}

/// Who signed a container, as the container itself says. It's only a claim until the signature
/// is checked.
///
/// A computer is named by its id, so it's the same one whichever of its keys it signs with. A
/// person's device is named by its key. Its second key has another name, but that one signs
/// grants only, and grants aren't counted by signer.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum SignedBy {
    Device(Arc<str>),
    Computer(Arc<str>),
}

impl SignedBy {
    pub fn read(container: &str) -> Result<Self, Refusal> {
        #[derive(Deserialize)]
        struct Signed {
            signer: Signer,
        }
        let signed: Signed =
            serde_json::from_str(container).map_err(|_| Refusal::RecordUndecodable)?;
        Ok(match signed.signer {
            Signer::Device { fingerprint } => Self::Device(fingerprint.into()),
            Signer::Computer { box_id } => Self::Computer(box_id.into()),
            // A form that a later version of that crate adds.
            _ => return Err(Refusal::RecordUndecodable),
        })
    }

    /// The room that a proven container of this signer may use.
    pub fn place(&self, env: &Env<'_>) -> Place<'_> {
        match self {
            Self::Computer(id) if **id == *env.machine_id => Place::Own,
            _ => Place::Delivered(self),
        }
    }
}

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(borrow)]
    record: &'a RawValue,
    payload: Option<String>,
}

/// A key book without keys. With it, a well-formed container ends at `signer_unknown`.
struct NoKeys;

impl KeyBook for NoKeys {
    fn device(&self, _: &str) -> Option<DeviceKey> {
        None
    }
    fn computer(&self, _: &str) -> Vec<[u8; 32]> {
        Vec::new()
    }
}

impl Held {
    /// The checks that need no key. A refusal here must leave no trace: anybody could have
    /// written such bytes, and an answer would vouch for a record that nobody signed.
    pub fn from_delivery(container: &str, issuer: &str, env: &Env<'_>) -> Result<Self, Refusal> {
        if container.len() > MAX_CONTAINER_BYTES {
            return Err(Refusal::RecordUndecodable);
        }
        let (record, digest, payload) = open(container)?;
        let (record_issuer, fleet_id) = match &record {
            Record::Grant(grant) => (&grant.issuer, &grant.fleet_id),
            Record::Revoke(revoke) => (&revoke.issuer, &revoke.fleet_id),
            Record::Deny(deny) => (&deny.issuer, &deny.fleet_id),
            Record::DenyLift(lift) => (&lift.issuer, &lift.fleet_id),
            _ => return Err(Refusal::KindInvalid),
        };
        // `open` reads two members. The full shape rules, and the checks that need no key,
        // stay with the crate that owns the format.
        let refused = records::verify(
            container.as_bytes(),
            &records::Context {
                expected_kinds: KINDS,
                fleet_id,
                machine_id: env.machine_id,
                now_ms: env.now_ms,
                keys: &NoKeys,
                first_apply: false,
            },
        )
        .err();
        if let Some(refusal) = refused.and_then(malformed) {
            return Err(refusal);
        }
        if record_issuer != issuer {
            return Err(Refusal::IssuerInvalid);
        }
        match refused {
            Some(WireRefusal::NotAddressed) => return Err(Refusal::WrongComputer),
            Some(WireRefusal::FleetScopeRefused) => return Err(Refusal::GrantFleetScope),
            _ => {}
        }
        match env.fleet() {
            None => return Err(Refusal::NoCurrentFleet),
            Some(current) if current != fleet_id => return Err(Refusal::FleetMismatch),
            Some(_) => {}
        }
        if refused == Some(WireRefusal::SignerFormRefused) {
            return Err(Refusal::SignerKindInvalid);
        }
        Self::new(record, digest, payload)
    }

    /// Reads a container that the guard took in earlier.
    pub fn from_stored(container: &str) -> Result<Self, Refusal> {
        let (record, digest, payload) = open(container)?;
        Self::new(record, digest, payload)
    }

    /// Reads a removal or a deny that this computer made and that has no signature yet.
    pub fn from_own(record: &str, payload: Option<&str>) -> Result<Self, Refusal> {
        let decoded = Record::decode(record.as_bytes()).map_err(|_| Refusal::RecordUndecodable)?;
        let payload = payload.map(|text| text.as_bytes().to_vec());
        Self::new(decoded, fingerprint(record.as_bytes()), payload)
    }

    fn new(record: Record, digest: String, payload: Option<Vec<u8>>) -> Result<Self, Refusal> {
        match record {
            Record::Grant(record) => {
                let Computers::Listed(computers) = &record.computers else {
                    return Err(Refusal::GrantFleetScope);
                };
                let payload = GrantPayload::decode(
                    payload.as_deref().ok_or(Refusal::PayloadMismatch)?,
                    RecordFacts {
                        id: &record.id,
                        computers,
                        payload_digest: &record.payload_digest,
                        issued_at_ms: i64::try_from(record.issued_at_ms)
                            .map_err(|_| Refusal::PayloadMismatch)?,
                    },
                )
                .map_err(|_| Refusal::PayloadMismatch)?;
                if payload.issuer() != record.issuer {
                    return Err(Refusal::PayloadMismatch);
                }
                let subjects = payload
                    .rows()
                    .iter()
                    .map(|row| format!("{}:{}", row.subject().kind.as_str(), row.subject().id))
                    .collect();
                Ok(Self {
                    id: record.id.as_str().into(),
                    digest: digest.clone(),
                    fleet_id: record.fleet_id,
                    issued_at_ms: record.issued_at_ms,
                    body: Body::Grant(Box::new(Grant {
                        id: record.id,
                        digest,
                        issued_at_ms: record.issued_at_ms,
                        deliver_until_ms: record.deliver_until_ms,
                        payload,
                        subjects,
                    })),
                    computers: record.computers,
                })
            }
            Record::Revoke(record) => Ok(Self {
                id: record.id.as_str().into(),
                digest,
                fleet_id: record.fleet_id,
                computers: record.computers,
                issued_at_ms: record.issued_at_ms,
                body: Body::Removal(record.cancels),
            }),
            Record::Deny(record) => Ok(Self {
                id: record.id.as_str().into(),
                digest,
                fleet_id: record.fleet_id.clone(),
                computers: record.computers.clone(),
                issued_at_ms: record.issued_at_ms,
                body: Body::Deny(Box::new(Deny {
                    payload: read_deny(&record, payload.as_deref())?,
                    record,
                })),
            }),
            Record::DenyLift(record) => Ok(Self {
                id: record.id.as_str().into(),
                digest,
                fleet_id: record.fleet_id.clone(),
                computers: record.computers.clone(),
                issued_at_ms: record.issued_at_ms,
                body: Body::Lift(record),
            }),
            _ => Err(Refusal::KindInvalid),
        }
    }

    pub fn grant(&self) -> Option<&Grant> {
        match &self.body {
            Body::Grant(grant) => Some(grant),
            _ => None,
        }
    }

    pub fn kind(&self) -> Kind {
        match self.body {
            Body::Grant(_) => Kind::Grant,
            Body::Removal(_) => Kind::Revoke,
            Body::Deny(_) => Kind::Deny,
            Body::Lift(_) => Kind::DenyLift,
        }
    }

    /// Whether the record says no: a removal or a deny. Nothing about its signer is asked after
    /// the signature, so once that was good, only its date can still keep it from counting.
    pub fn is_no(&self) -> bool {
        matches!(self.kind(), Kind::Revoke | Kind::Deny)
    }

    /// The moment from which the record's date doesn't keep it waiting.
    pub fn due_at_ms(&self) -> u64 {
        let ahead = if self.is_no() {
            MAX_AHEAD_OF_A_NO_MS
        } else {
            MAX_AHEAD_MS
        };
        self.issued_at_ms.saturating_sub(ahead)
    }

    pub fn in_current_fleet(&self, env: &Env<'_>) -> bool {
        env.fleet() == Some(&self.fleet_id)
    }

    /// Whether the record belongs to the current fleet and names this computer. The computer
    /// is asked again after the delivery, because a store can be restored on another one.
    pub fn counts_here(&self, env: &Env<'_>) -> bool {
        self.in_current_fleet(env)
            && match &self.computers {
                Computers::Fleet => true,
                Computers::Listed(ids) => ids
                    .binary_search_by(|id| id.as_str().cmp(env.machine_id))
                    .is_ok(),
            }
    }
}

fn read_deny(
    record: &records::Deny,
    payload: Option<&[u8]>,
) -> Result<Option<DenyPayload>, Refusal> {
    let read = DenyPayload::decode(
        payload.ok_or(Refusal::PayloadMismatch)?,
        DenyRecordFacts {
            id: &record.id,
            issuer: &record.issuer,
            computers: &deny_computers(&record.computers),
            payload_digest: &record.payload_digest,
        },
    );
    match read {
        Ok(payload) => Ok(Some(payload)),
        Err(refusal) if NOT_ITS_PAYLOAD.contains(&refusal.code) => Err(Refusal::PayloadMismatch),
        Err(_) => Ok(None),
    }
}

pub(crate) fn deny_computers(computers: &Computers) -> DenyComputers {
    match computers {
        Computers::Listed(ids) => DenyComputers::Listed(ids.clone()),
        Computers::Fleet => DenyComputers::Fleet,
    }
}

fn open(container: &str) -> Result<(Record, String, Option<Vec<u8>>), Refusal> {
    let envelope: Envelope<'_> =
        serde_json::from_str(container).map_err(|_| Refusal::RecordUndecodable)?;
    let bytes = envelope.record.get().as_bytes();
    let record = Record::decode(bytes)
        .map_err(|refusal| malformed(refusal).unwrap_or(Refusal::RecordUndecodable))?;
    let payload = envelope
        .payload
        .map(|text| URL_SAFE_NO_PAD.decode(text))
        .transpose()
        .map_err(|_| Refusal::RecordUndecodable)?;
    Ok((record, fingerprint(bytes), payload))
}

fn malformed(refusal: WireRefusal) -> Option<Refusal> {
    match refusal {
        WireRefusal::RecordInvalid | WireRefusal::RecordNotCanonical => {
            Some(Refusal::RecordUndecodable)
        }
        WireRefusal::KindUnexpected => Some(Refusal::KindInvalid),
        _ => None,
    }
}
