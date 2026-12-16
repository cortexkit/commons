//! `agent.waiting_for`: the read a participant makes before importing or
//! activating late data. Agents and Projects serves it, not agent-data
//! participants (CONTRACT.md §7.11).

use serde::{de::Error as _, Deserialize, Deserializer, Serialize};

use crate::{deserialize_object, refs::CutId};

pub const METHOD: &str = "agent.waiting_for";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct WaitingForRequest {
    pub agent_id: String,
}

impl WaitingForRequest {
    pub fn new(agent_id: impl Into<String>) -> Self {
        Self {
            agent_id: agent_id.into(),
        }
    }
}

impl<'de> Deserialize<'de> for WaitingForRequest {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            agent_id: String,
        }

        let wire: Wire = deserialize_object(de)?;
        Ok(Self::new(wire.agent_id))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct WaitingForReply {
    pub agent_id: String,
    pub waiting: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cut_id: Option<CutId>,
}

impl WaitingForReply {
    pub fn new(
        agent_id: impl Into<String>,
        waiting: bool,
        since_ms: Option<u64>,
        cut_id: Option<CutId>,
    ) -> Result<Self, &'static str> {
        let reply = Self {
            agent_id: agent_id.into(),
            waiting,
            since_ms,
            cut_id,
        };
        reply.validate()?;
        Ok(reply)
    }

    /// Requires a cut id when data is waiting; only that cut may be used for
    /// a late import.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.waiting && self.cut_id.is_none() {
            return Err("agent.waiting_for requires cut_id when waiting is true");
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for WaitingForReply {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            agent_id: String,
            waiting: bool,
            since_ms: Option<u64>,
            cut_id: Option<CutId>,
        }

        let wire: Wire = deserialize_object(de)?;
        Self::new(wire.agent_id, wire.waiting, wire.since_ms, wire.cut_id).map_err(D::Error::custom)
    }
}
