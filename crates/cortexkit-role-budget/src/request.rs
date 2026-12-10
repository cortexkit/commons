use serde::{de::DeserializeOwned, Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::{MALFORMED, MAX_NANOS};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Kind {
    Model,
    Media,
    Search,
    Connector,
    Embedding,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct VerdictRequest {
    pub request_id: String,
    pub kind: Kind,
    #[serde(with = "crate::nanos")]
    pub est_cost_nanos: u64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub agent_id: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub project_id: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub credential_id: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub decision_id: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub hold_id: Option<String>,
}

impl VerdictRequest {
    pub fn new(request_id: impl Into<String>, kind: Kind, est_cost_nanos: u64) -> Self {
        Self {
            request_id: request_id.into(),
            kind,
            est_cost_nanos,
            agent_id: None,
            project_id: None,
            credential_id: None,
            decision_id: None,
            hold_id: None,
        }
    }

    /// Attribution from the daemon-supplied route information, not the incoming body.
    pub fn with_agent_id(mut self, id: impl Into<String>) -> Self {
        self.agent_id = Some(id.into());
        self
    }

    pub fn with_project_id(mut self, id: impl Into<String>) -> Self {
        self.project_id = Some(id.into());
        self
    }

    pub fn with_credential_id(mut self, id: impl Into<String>) -> Self {
        self.credential_id = Some(id.into());
        self
    }

    pub fn with_decision_id(mut self, id: impl Into<String>) -> Self {
        self.decision_id = Some(id.into());
        self
    }

    pub fn with_hold_id(mut self, id: impl Into<String>) -> Self {
        self.hold_id = Some(id.into());
        self
    }

    /// Check the bounds of a constructed or decoded request.
    pub fn validate(&self) -> Result<(), ValidationError> {
        if !(1..=128).contains(&self.request_id.len())
            || !self
                .request_id
                .bytes()
                .all(|byte| (0x21..=0x7e).contains(&byte))
        {
            return Err(ValidationError::new("request_id"));
        }
        if self.est_cost_nanos > MAX_NANOS {
            return Err(ValidationError::new("est_cost_nanos"));
        }
        Ok(())
    }
}

/// A malformed request. Send `code` and put `field` in the refusal's detail.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ValidationError {
    pub code: &'static str,
    pub field: String,
}

impl ValidationError {
    fn new(field: impl Into<String>) -> Self {
        Self {
            code: MALFORMED,
            field: field.into(),
        }
    }
}

impl std::fmt::Display for ValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.field)
    }
}

impl std::error::Error for ValidationError {}

/// Decode and validate the closed `budget.verdict` params object.
/// The budget owner separately checks the caller's principal and looks up
/// prior verdicts by request id.
pub fn validate_verdict_request(params: &Value) -> Result<VerdictRequest, ValidationError> {
    let members = params
        .as_object()
        .ok_or_else(|| ValidationError::new("params"))?;
    for field in members.keys() {
        match field.as_str() {
            "request_id" | "kind" | "est_cost_nanos" | "agent_id" | "project_id"
            | "credential_id" | "decision_id" | "hold_id" => {}
            _ => return Err(ValidationError::new(field)),
        }
    }
    let request = VerdictRequest {
        request_id: required(members, "request_id")?,
        kind: required(members, "kind")?,
        est_cost_nanos: required(members, "est_cost_nanos")?,
        agent_id: optional(members, "agent_id")?,
        project_id: optional(members, "project_id")?,
        credential_id: optional(members, "credential_id")?,
        decision_id: optional(members, "decision_id")?,
        hold_id: optional(members, "hold_id")?,
    };
    request.validate()?;
    Ok(request)
}

fn required<T: DeserializeOwned>(
    members: &Map<String, Value>,
    field: &str,
) -> Result<T, ValidationError> {
    optional(members, field)?.ok_or_else(|| ValidationError::new(field))
}

fn optional<T: DeserializeOwned>(
    members: &Map<String, Value>,
    field: &str,
) -> Result<Option<T>, ValidationError> {
    members
        .get(field)
        .map(|value| T::deserialize(value).map_err(|_| ValidationError::new(field)))
        .transpose()
}

fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}
