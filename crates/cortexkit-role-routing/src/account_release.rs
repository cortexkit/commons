//! `route.account_release`, gated by `account_release`: the run behind an earlier
//! `route.account_for` ends without having started, so the router takes back what the
//! question left behind. An unknown id is an ordinary answer, not a refusal.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::account::ADMISSION_ID_MAX_CHARS;
use crate::errors::Refusal;
use crate::members::Members;

/// The `admission_id` of the question to take back, from the runner that asked it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct AccountReleaseRequest {
    pub admission_id: String,
}

impl AccountReleaseRequest {
    pub fn new(admission_id: impl Into<String>) -> Self {
        Self {
            admission_id: admission_id.into(),
        }
    }
}

/// What the router took back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AccountRelease {
    pub admission_id: String,
    /// The admission's state as the router names it. `None`, sent as `null`, when no
    /// admission exists; a card can be withdrawn all the same.
    #[serde(default)]
    pub state: Option<String>,
    /// Whether anything was withdrawn, freed or given back.
    pub released: bool,
    /// Whether an unstarted admission's lease ended by this call.
    pub lease_ended: bool,
}

/// The `route.account_release` answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AccountReleaseAnswer {
    pub release: AccountRelease,
}

impl AccountReleaseAnswer {
    /// Nothing known for the id and nothing taken back.
    pub fn new(admission_id: impl Into<String>) -> Self {
        Self {
            release: AccountRelease {
                admission_id: admission_id.into(),
                state: None,
                released: false,
                lease_ended: false,
            },
        }
    }

    /// Name the state of the admission that exists for the id.
    pub fn with_state(mut self, state: impl Into<String>) -> Self {
        self.release.state = Some(state.into());
        self
    }

    /// Something was withdrawn, freed or given back.
    pub fn with_released(mut self) -> Self {
        self.release.released = true;
        self
    }

    /// The lease of an unstarted admission ended, which also counts as released.
    pub fn with_lease_ended(mut self) -> Self {
        self.release.released = true;
        self.release.lease_ended = true;
        self
    }
}

/// Decode a request after discovery has declared `account_release`. An unknown member is
/// refused by name.
pub fn parse_account_release_request(params: &Value) -> Result<AccountReleaseRequest, Refusal> {
    let members = Members::of(params)?;
    if let Some(field) = members.object.keys().find(|key| *key != "admission_id") {
        return Err(members.refuse(field, format!("{field} is not a member")));
    }
    Ok(AccountReleaseRequest::new(
        members.text("admission_id", Some(ADMISSION_ID_MAX_CHARS))?,
    ))
}

/// A violation visible from the request and answer alone.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AccountReleaseProblem {
    AdmissionId,
    /// `lease_ended` without `released`, or without an admission.
    LeaseEnded,
}

impl std::fmt::Display for AccountReleaseProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::AdmissionId => "release.admission_id does not echo the request",
            Self::LeaseEnded => "release.lease_ended needs an admission's state and released: true",
        })
    }
}

/// Check the echo, and that a lease ended only where an admission existed and something
/// was released. Whether the admission had started needs router state.
pub fn check_account_release(
    request: &AccountReleaseRequest,
    answer: &AccountReleaseAnswer,
) -> Result<(), AccountReleaseProblem> {
    let release = &answer.release;
    if release.admission_id != request.admission_id {
        return Err(AccountReleaseProblem::AdmissionId);
    }
    if release.lease_ended && !(release.released && release.state.is_some()) {
        return Err(AccountReleaseProblem::LeaseEnded);
    }
    Ok(())
}
