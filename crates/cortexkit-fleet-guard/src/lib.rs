#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod effect;
mod env;
mod guard;
mod held;
mod prepare;
mod refusal;
mod state;

use cingulate_grant::{Action, GrantPayload, Holder, Resource, Subject};
use serde::{Deserialize, Serialize};

pub use cingulate_grant;
pub use cortexkit_fleet_records;
pub use cortexkit_fleet_records::{result::State as AnswerState, Cancel};
pub use env::Env;
pub use guard::{Guard, Review, Rules};
pub use held::Grant;
pub use prepare::{Draft, Prepared, Scope};
pub use refusal::{Class, Refusal};
pub use state::{
    Mark, PartUsage, State, Usage, MAX_GRANTS, MAX_GRANT_BYTES, MAX_REMOVALS, MAX_REMOVAL_BYTES,
    MAX_UNVERIFIED, MAX_UNVERIFIED_BYTES, STATE_FORMAT,
};

/// 32 lowercase hex characters, like every id in a fleet record.
pub type GrantId = String;
/// 32 lowercase hex characters, like every id in a fleet record.
pub type RevokeId = String;
/// 32 lowercase hex characters, like every id in a fleet record.
pub type MachineId = String;

/// The name of the file beside the store that holds [`State::mark`].
pub const MARK_FILE: &str = "fleet-guard.mark";

/// The files that must stay out of every backup. If the mark file came back together with
/// an old state, the two would match, and the guard couldn't tell that removals are missing.
pub const LEFT_OUT_OF_BACKUPS: &[&str] = &[MARK_FILE];

/// What one step decided.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct Step<T> {
    /// The state to save, or `None` when the old one still says everything.
    pub state: Option<State>,
    /// Everything that is allowed now, never a difference. `None` when the step can't have
    /// changed it. Save it together with `state`.
    pub in_effect: Option<InEffect>,
    /// What to report once both are saved: the answer about a delivered record, and every
    /// answer that the carrier hasn't taken over yet.
    pub answers: Vec<Answer>,
    /// What the operation itself gives back.
    pub reply: T,
}

/// Every permission from records of the current fleet that counts on this computer.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct InEffect {
    /// Sorted by row key, which can occur more than once, see [`Row`].
    pub rows: Vec<Row>,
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
    /// The guard hasn't caught up with this fleet, so a removal may be missing. The module
    /// decides whether it asks the person or says no. It must not simply allow.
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

/// One signed grant, see [`Guard::record`].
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
    /// Why it doesn't count: the reason from its [`Answer`].
    pub reason: String,
    /// `false` means that nobody has checked the signature yet. What the payload says is then
    /// only the claim of whoever sent the container. Never show it as something that the
    /// person approved, and never offer to confirm it.
    pub proven: bool,
}

/// An own removal that still needs the signature of this computer.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct RemovalToSign {
    pub id: RevokeId,
    /// The canonical `fleet-revoke/v1` record.
    pub record: Vec<u8>,
}
