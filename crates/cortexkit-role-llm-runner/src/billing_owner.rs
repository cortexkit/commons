//! Billing attribution from a session's own scope stamp (CONTRACT §9.40).

use serde::{Deserialize, Serialize};

/// Store this when opening a session, before its first paid step.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct BillingOwner {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default)]
    pub billed_to_parent: bool,
}

impl BillingOwner {
    /// Read attribution from the service's stamp for the session, not from
    /// the send body or a route a non-owner used to send to the session.
    pub fn from_stamp(
        agent_id: Option<&str>,
        on_behalf_of_agent: Option<&str>,
        project_id: Option<&str>,
        billed_to_parent: bool,
    ) -> Self {
        Self {
            agent_id: agent_id.or(on_behalf_of_agent).map(str::to_owned),
            project_id: project_id.map(str::to_owned),
            billed_to_parent,
        }
    }

    /// Compare a fresh stamp with the stored owner, regardless of epoch.
    /// `ran_before` distinguishes a new session from a session that already
    /// ran without a stored owner. A refusal must be recorded separately and
    /// kept even if a later stamp matches the first owner again.
    pub fn stays(stored: Option<&Self>, now: &Self, ran_before: bool) -> bool {
        match stored {
            Some(stored) => (!stored.billed_to_parent && !now.billed_to_parent) || stored == now,
            None => !now.billed_to_parent || !ran_before,
        }
    }
}
