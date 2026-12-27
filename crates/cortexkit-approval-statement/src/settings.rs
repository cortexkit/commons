//! The answer to a card for changed settings.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use crate::{canonical, decimal, is_canonical, members, ApprovalKey};

/// The `v` of a paired device's statement.
pub const PAIRED_VERSION: &str = "ck-config-consent/v3";
/// The `v` of a statement of Alfonso on the same computer.
pub const LOCAL_VERSION: &str = "ck-config-consent-local/v1";

/// How far the clock of the device may be off, on both sides of the allowed time.
pub const CLOCK_SKEW_MS: u64 = 30_000;

const APPROVED: &str = "approved";
const DECLINED: &str = "declined";

const COMMON: [&str; 8] = [
    "v",
    "computer",
    "elicitation_id",
    "round",
    "plan_digest",
    "base_revision",
    "decision",
    "issued_at_ms",
];

/// Who says that it signed. It's a claim until the signature verifies with the key that
/// the caller has for this signer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signer {
    /// A phone, or Alfonso on another computer.
    Paired {
        device_fingerprint: String,
        pairing_id: String,
    },
    /// Alfonso on this computer.
    Local { key_fingerprint: String },
}

/// A statement as it was signed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    /// The computer's static public key, 64 lowercase hex digits.
    pub computer: String,
    pub signer: Signer,
    /// The card, and how often it had been opened again.
    pub elicitation_id: String,
    pub round: u64,
    /// `sha256:<64 hex>` of the plan.
    pub plan_digest: String,
    pub base_revision: String,
    pub approved: bool,
    pub issued_at_ms: u64,
}

impl Statement {
    /// `None` unless the bytes are exactly a statement of one of the two versions in its
    /// canonical form.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let paired: Vec<&str> = [&COMMON[..], &["device_fingerprint", "pairing_id"]].concat();
        let local: Vec<&str> = [&COMMON[..], &["local_key_fingerprint"]].concat();
        let (mut read, version) = members(bytes, &paired)
            .map(|read| (read, PAIRED_VERSION))
            .or_else(|| members(bytes, &local).map(|read| (read, LOCAL_VERSION)))?;
        if read["v"] != version || !is_canonical(bytes, &read) {
            return None;
        }
        let mut take = |name: &str| read.remove(name);
        Some(Self {
            signer: if version == PAIRED_VERSION {
                Signer::Paired {
                    device_fingerprint: take("device_fingerprint")?,
                    pairing_id: take("pairing_id")?,
                }
            } else {
                Signer::Local {
                    key_fingerprint: take("local_key_fingerprint")?,
                }
            },
            approved: match take("decision")?.as_str() {
                APPROVED => true,
                DECLINED => false,
                _ => return None,
            },
            round: decimal(&take("round")?)?,
            issued_at_ms: decimal(&take("issued_at_ms")?)?,
            computer: take("computer")?,
            elicitation_id: take("elicitation_id")?,
            plan_digest: take("plan_digest")?,
            base_revision: take("base_revision")?,
        })
    }

    /// The bytes that a device signs.
    pub fn to_bytes(&self) -> Vec<u8> {
        let (round, issued_at_ms) = (self.round.to_string(), self.issued_at_ms.to_string());
        let mut members = BTreeMap::from([
            ("computer", self.computer.as_str()),
            ("elicitation_id", &self.elicitation_id),
            ("round", &round),
            ("plan_digest", &self.plan_digest),
            ("base_revision", &self.base_revision),
            ("decision", if self.approved { APPROVED } else { DECLINED }),
            ("issued_at_ms", &issued_at_ms),
        ]);
        match &self.signer {
            Signer::Paired {
                device_fingerprint,
                pairing_id,
            } => members.extend([
                ("v", PAIRED_VERSION),
                ("device_fingerprint", device_fingerprint),
                ("pairing_id", pairing_id),
            ]),
            Signer::Local { key_fingerprint } => members.extend([
                ("v", LOCAL_VERSION),
                ("local_key_fingerprint", key_fingerprint.as_str()),
            ]),
        }
        canonical(&members)
    }
}

/// What the caller asked for.
#[derive(Debug, Clone)]
pub struct Asked<'a> {
    /// This computer's static public key, 64 lowercase hex digits.
    pub computer: &'a str,
    pub plan_digest: &'a str,
    pub base_revision: &'a str,
    /// The card and its present round, for the program that filed it. A program that
    /// doesn't know the card has to make sure by `issued_ms` that an earlier answer to
    /// the same plan doesn't count again.
    pub card: Option<(&'a str, u64)>,
    /// When the answer may have been signed. [`CLOCK_SKEW_MS`] is added on both sides.
    pub issued_ms: RangeInclusive<u64>,
}

/// The first check that an answer fails, in the order in which they run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refusal {
    /// Not a statement in its exact form.
    Form,
    /// It's about another computer.
    Computer,
    /// It's about another card, plan or base revision.
    Plan,
    /// The card has been opened again since.
    Round,
    /// The caller has no key for this signer.
    Key,
    /// The key didn't sign these bytes.
    Signature,
    /// It was signed too early or too late.
    Time,
    /// It's a "no".
    Declined,
}

/// Check an approval. `key_of` gives the key that counts for the signer named in the
/// statement, from the caller's own list; an error of its own passes through.
pub fn verify_approval<E: From<Refusal>>(
    statement: &[u8],
    signature: &[u8],
    asked: &Asked<'_>,
    key_of: impl FnOnce(&Signer) -> Result<Option<ApprovalKey>, E>,
) -> Result<Statement, E> {
    let refuse_unless = |holds: bool, refusal| if holds { Ok(()) } else { Err(E::from(refusal)) };
    let read = Statement::parse(statement).ok_or(Refusal::Form)?;
    refuse_unless(read.computer == asked.computer, Refusal::Computer)?;
    refuse_unless(
        read.plan_digest == asked.plan_digest
            && read.base_revision == asked.base_revision
            && asked.card.is_none_or(|(id, _)| read.elicitation_id == id),
        Refusal::Plan,
    )?;
    refuse_unless(
        asked.card.is_none_or(|(_, round)| read.round == round),
        Refusal::Round,
    )?;
    let key = key_of(&read.signer)?.ok_or(Refusal::Key)?;
    if let Signer::Local { key_fingerprint } = &read.signer {
        refuse_unless(key.fingerprint() == *key_fingerprint, Refusal::Key)?;
    }
    refuse_unless(key.verifies(statement, signature), Refusal::Signature)?;
    let earliest = asked.issued_ms.start().saturating_sub(CLOCK_SKEW_MS);
    let latest = asked.issued_ms.end().saturating_add(CLOCK_SKEW_MS);
    refuse_unless(
        (earliest..=latest).contains(&read.issued_at_ms),
        Refusal::Time,
    )?;
    refuse_unless(read.approved, Refusal::Declined)?;
    Ok(read)
}
