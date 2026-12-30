#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod carrier;
mod effect;
mod env;
mod guard;
mod held;
mod prepare;
mod refusal;
mod state;

use cingulate_grant::{
    covers, AccessRequest, Action, Covers, DenyPayload, GrantPayload, Holder, Resource, Subject,
};
use serde::{ser::Error as _, Deserialize, Serialize, Serializer};

pub use carrier::{BookError, BookList, CarrierBook, Taken, Unread, UnreadReason};
pub use cingulate_grant;
pub use cortexkit_fleet_records;
pub use cortexkit_fleet_records::{result::State as AnswerState, Cancel};
pub use env::{Env, Tap};
pub use guard::{Guard, Review, Rules};
pub use held::Grant;
pub use prepare::{Draft, Forbid, Prepared, Scope};
pub use refusal::{Class, Refusal};
pub use state::{
    Mark, PartUsage, State, Usage, DENIES_KEPT_FOR_OWN, DENY_BYTES_KEPT_FOR_OWN, MAX_DENIES,
    MAX_DENIES_PER_SIGNER, MAX_DENY_BYTES, MAX_DENY_BYTES_PER_SIGNER, MAX_GRANTS, MAX_GRANT_BYTES,
    MAX_REMOVALS, MAX_REMOVALS_PER_SIGNER, MAX_REMOVAL_BYTES, MAX_REMOVAL_BYTES_PER_SIGNER,
    MAX_UNVERIFIED, MAX_UNVERIFIED_BYTES, REMOVALS_KEPT_FOR_OWN, REMOVAL_BYTES_KEPT_FOR_OWN,
    STATE_FORMAT,
};

/// 32 lowercase hex characters, like every id in a fleet record.
pub type GrantId = String;
/// 32 lowercase hex characters, like every id in a fleet record.
pub type RevokeId = String;
/// 32 lowercase hex characters, like every id in a fleet record.
pub type DenyId = String;
/// 32 lowercase hex characters, like every id in a fleet record.
pub type MachineId = String;

/// The name of the file beside the store that holds [`State::mark`].
pub const MARK_FILE: &str = "fleet-guard.mark";

/// The files that must stay out of every backup. If the mark file came back together with
/// an old state, the two would match, and the guard couldn't tell that removals and denies are
/// missing.
pub const LEFT_OUT_OF_BACKUPS: &[&str] = &[MARK_FILE];

/// What one step decided.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct Step<T> {
    /// The state to save, or `None` when the old one still says everything.
    pub state: Option<State>,
    /// Everything that is allowed and denied now, never a difference. `None` when the step can't have
    /// changed it. Save it together with `state`.
    pub in_effect: Option<InEffect>,
    /// What to report once both are saved: the answer about a delivered record, and every
    /// answer that the carrier hasn't taken over yet.
    pub answers: Vec<Answer>,
    /// What the operation itself gives back.
    pub reply: T,
}

/// Every permission and every "Don't allow" from records of the current fleet that counts on
/// this computer.
///
/// **Ask [`Self::denied`] before you look at `rows`** or at anything else that could allow the
/// request.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct InEffect {
    /// Sorted by row key, which can occur more than once, see [`Row`].
    pub rows: Vec<Row>,
    /// Every deny in force, sorted by id. They count while `rows` are paused, too.
    pub denies: Vec<DenyInForce>,
    /// The ids of the denies that would be in force, but that this version can't read, sorted.
    /// Nobody here can tell what they forbid, so [`Self::denied`] doesn't know them. Say in the
    /// module's health that they need a newer version.
    pub unread_denies: Vec<DenyId>,
}

impl InEffect {
    /// The deny that stands against this request, if there is one.
    ///
    /// Ask it before anything else, for every target of a request. One denied target refuses
    /// the whole request, whatever allows it: a permission from a record, one that the module
    /// keeps for itself, or a person who has just allowed it once. Don't show a card for it,
    /// because only a lift can change the answer.
    ///
    /// A deny that could mean this request, while the facts don't settle it, counts as a no,
    /// too. Of several, the one that surely covers the request is given before one that only
    /// could, and then the one with the smallest id.
    #[must_use]
    pub fn denied(&self, request: &AccessRequest<'_>) -> Option<&DenyInForce> {
        let mut perhaps = None;
        for deny in &self.denies {
            match covers(&deny.payload, request) {
                Covers::Yes => return Some(deny),
                Covers::CannotTell => perhaps = perhaps.or(Some(deny)),
                Covers::No => {}
            }
        }
        perhaps
    }
}

/// What [`Guard::denies_kept`] finds.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct DeniesKept {
    /// Sorted by id.
    pub denies: Vec<DenyInForce>,
    /// The ids of those that this version can't read, sorted. Nobody here can tell what they
    /// forbid, so the module can't take them over yet.
    pub unread: Vec<DenyId>,
}

/// A "Don't allow" that counts on this computer. It has no end of its own: only a lift from a
/// person's device ends it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct DenyInForce {
    pub id: DenyId,
    /// SHA-256 of the record's bytes. A lift names a deny by both, id and digest.
    pub digest: String,
    /// What it forbids. Serialized, it's the JSON object that was signed.
    #[serde(serialize_with = "signed_object")]
    pub payload: DenyPayload,
}

fn signed_object<S: Serializer>(payload: &DenyPayload, serializer: S) -> Result<S::Ok, S::Error> {
    serde_json::from_slice::<serde_json::Value>(payload.canonical_bytes())
        .map_err(S::Error::custom)?
        .serialize(serializer)
}

/// One holder, one subject, and what is allowed with it.
///
/// Several rows can have the same `row_key`, and each of them counts. They differ in what
/// the key doesn't hold (destination, methods, words), or in the grants that give their
/// actions, so that `grants` and `expires_at_ms` are right for every action of a row.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct Row {
    /// Derived from holder, subject and resource. The key that a removal names.
    pub row_key: String,
    pub holder: Holder,
    pub subject: Subject,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource: Option<Resource>,
    /// When present, the row allows these HTTP methods and no others.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub methods: Option<Vec<String>>,
    pub actions: Vec<Action>,
    /// The grants that each give all of these actions.
    pub grants: Vec<GrantRef>,
    /// When the last of `grants` ends, or `None` when one of them has no end.
    pub expires_at_ms: Option<u64>,
    /// Permissions are paused until the first book, during a hold, or until catch-up. A
    /// removal may be missing. The module must not simply allow.
    pub paused: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct GrantRef {
    pub id: GrantId,
    pub digest: String,
}

/// What the carrier reports about one record. Its members are those of the carrier's report
/// call, except the running number that the sender counts for each start of the module.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Answer {
    pub record_id: String,
    pub record_digest: String,
    pub state: AnswerState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
}

impl Answer {
    fn outcome(&self) -> state::Outcome {
        state::Outcome {
            state: self.state,
            reason: self.reason.clone(),
            superseded_by: self.superseded_by.clone(),
        }
    }
}

/// How much one page may hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PageLimit {
    pub containers: usize,
    /// Of the containers themselves. Text that is encoded again for the way, for example as
    /// base64url, needs a third more.
    pub bytes: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct Page {
    /// The exact bytes that were delivered.
    pub containers: Vec<Vec<u8>>,
    /// Pass it on to get the next page, also after a restart. `None` at the end.
    pub next_cursor: Option<String>,
}

/// One page of the recovery inventory, see [`Guard::inventory`].
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct InventoryPage {
    /// The lowercase hex SHA-256 of the entire inventory, not just this page.
    pub snapshot: String,
    /// The exact bytes that were delivered.
    pub containers: Vec<Vec<u8>>,
    /// Pass it on with `snapshot` to get the next page. `None` at the end.
    pub next_cursor: Option<String>,
    /// Own removals and denies whose signed containers have not come back yet.
    pub to_sign: usize,
}

/// One signed grant or deny, see [`Guard::record`].
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct Record {
    /// The exact bytes that were delivered.
    pub container: Vec<u8>,
    /// SHA-256 of the record in it.
    pub digest: String,
    /// `false` means that nobody has checked the signature yet. The container is then only
    /// the claim of whoever sent it. Never show it as something that the person approved, and
    /// never offer to confirm it.
    pub proven: bool,
}

/// A grant that doesn't count now and still can, see [`Guard::waiting`].
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct Waiting {
    pub id: GrantId,
    /// SHA-256 of the record's bytes. Together with the id it names one exact record.
    pub digest: String,
    /// What the grant would allow. Only a claim while `proven` is `false`.
    pub payload: GrantPayload,
    /// Why it doesn't count: the reason from its [`Answer`]. Offer the
    /// person to confirm the same permission with a check only if it's `needs_check`.
    pub reason: String,
    /// `false` means that nobody has checked the signature yet. What the payload says is then
    /// only the claim of whoever sent the container. Never show it as something that the
    /// person approved, and never offer to confirm it.
    pub proven: bool,
}

/// The kinds of records that a guard makes and its computer signs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum OwnKind {
    Removal,
    Deny,
}

/// An own removal or deny that still needs the signature of this computer.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct RecordToSign {
    pub kind: OwnKind,
    pub id: String,
    /// The canonical `fleet-revoke/v1` or `fleet-deny/v1` record.
    pub record: Vec<u8>,
    /// The canonical payload that belongs into the container of a deny. `None` for a removal.
    pub payload: Option<Vec<u8>>,
}
