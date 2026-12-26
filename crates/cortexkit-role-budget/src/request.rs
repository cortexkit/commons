use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{present, EstCovers, MediaKind, MediaSpend, MediaUse, MALFORMED, MAX_NANOS};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CardPolicy {
    /// Ask the owner to refuse instead of opening an approval card.
    Never,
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
        with = "crate::optional_nanos",
        skip_serializing_if = "Option::is_none"
    )]
    pub max_cost_nanos: Option<u64>,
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
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub media: Option<MediaSpend>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub card: Option<CardPolicy>,
    /// Says that both amounts are for the whole run, not only for its next step.
    /// Send it only while the owner lists `budget-run-estimate/v1`.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub est_covers: Option<EstCovers>,
}

impl VerdictRequest {
    pub fn new(request_id: impl Into<String>, kind: Kind, est_cost_nanos: u64) -> Self {
        Self {
            request_id: request_id.into(),
            kind,
            est_cost_nanos,
            max_cost_nanos: None,
            agent_id: None,
            project_id: None,
            credential_id: None,
            decision_id: None,
            hold_id: None,
            media: None,
            card: None,
            est_covers: None,
        }
    }

    pub fn with_max_cost_nanos(mut self, max_cost_nanos: u64) -> Self {
        self.max_cost_nanos = Some(max_cost_nanos);
        self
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

    pub fn with_media(mut self, media: MediaSpend) -> Self {
        self.media = Some(media);
        self
    }

    pub fn with_card(mut self, card: CardPolicy) -> Self {
        self.card = Some(card);
        self
    }

    /// Reserve for the whole run, on the request that places its hold.
    pub fn with_est_covers(mut self, est_covers: EstCovers) -> Self {
        self.est_covers = Some(est_covers);
        self
    }

    /// After looking up a prior request by id whose hold or card is open, or whose hold a
    /// call was matched to, the owner can use this member name in a `malformed` refusal if
    /// the facts of a media spend have changed. For every other kind the owner goes by the
    /// request id alone and the first request's terms stay, so there is no difference.
    pub fn first_repeat_difference(&self, prior: &Self) -> Option<&'static str> {
        if self.media.is_none() && prior.media.is_none() {
            None
        } else if self.media != prior.media {
            Some("media")
        } else if self.est_cost_nanos != prior.est_cost_nanos {
            Some("est_cost_nanos")
        } else if self.max_cost_nanos != prior.max_cost_nanos {
            Some("max_cost_nanos")
        } else {
            None
        }
    }

    /// Check the bounds of a constructed or decoded request.
    pub fn validate(&self) -> Result<(), ValidationError> {
        if !crate::is_wire_id(&self.request_id) {
            return Err(ValidationError::new("request_id"));
        }
        if self.est_cost_nanos > MAX_NANOS {
            return Err(ValidationError::new("est_cost_nanos"));
        }
        if self
            .max_cost_nanos
            .is_some_and(|max| !(self.est_cost_nanos..=MAX_NANOS).contains(&max))
        {
            return Err(ValidationError::new("max_cost_nanos"));
        }
        if self.kind == Kind::Media && self.card.is_some() {
            return Err(ValidationError::new("card"));
        }
        if let Some(est_covers) = &self.est_covers {
            // An owner that passed over a value it doesn't know would reserve
            // for one step what may be meant for more.
            if *est_covers != EstCovers::Run || self.hold_id.is_some() || self.media.is_some() {
                return Err(ValidationError::new("est_covers"));
            }
        }
        if let Some(media) = &self.media {
            if self.kind != Kind::Media {
                return Err(ValidationError::new("media"));
            }
            if matches!(media.kind, MediaKind::Unknown(_)) {
                return Err(ValidationError::new("media.kind"));
            }
            if matches!(media.media_use, MediaUse::Unknown(_)) {
                return Err(ValidationError::new("media.use"));
            }
            if media.media_use == MediaUse::Alfonso {
                if self.agent_id.is_none() {
                    return Err(ValidationError::new("agent_id"));
                }
                if self.hold_id.is_some() {
                    return Err(ValidationError::new("hold_id"));
                }
            }
            for (field, text, max) in [
                ("media.provider", &media.provider, 256),
                ("media.model", &media.model, 256),
                ("media.output", &media.output, 200),
            ] {
                if text.is_empty() || text.chars().take(max + 1).count() > max {
                    return Err(ValidationError::new(field));
                }
            }
            if media
                .output
                .contains(['\n', '\r', '\x0b', '\x0c', '\u{85}', '\u{2028}', '\u{2029}'])
            {
                return Err(ValidationError::new("media.output"));
            }
        }
        Ok(())
    }
}

/// A request whose price the spender can't know, so `est_cost_nanos` is left
/// out. It has no estimate to read, because unknown must never pass for zero.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct UnpricedVerdictRequest {
    pub request_id: String,
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision_id: Option<String>,
    /// Extends this hold. Only an owner that lists
    /// `budget-unpriced-extend/v1` accepts it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hold_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card: Option<CardPolicy>,
}

impl UnpricedVerdictRequest {
    pub fn new(request_id: impl Into<String>, kind: Kind) -> Self {
        Self {
            request_id: request_id.into(),
            kind,
            agent_id: None,
            project_id: None,
            credential_id: None,
            decision_id: None,
            hold_id: None,
            card: None,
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

    /// Extend this hold instead of placing a new one. Send it only while the
    /// owner lists `budget-unpriced-extend/v1`.
    pub fn with_hold_id(mut self, id: impl Into<String>) -> Self {
        self.hold_id = Some(id.into());
        self
    }

    pub fn with_card(mut self, card: CardPolicy) -> Self {
        self.card = Some(card);
        self
    }

    /// Check the bounds of a constructed or decoded request.
    pub fn validate(&self) -> Result<(), ValidationError> {
        if !crate::is_wire_id(&self.request_id) {
            return Err(ValidationError::new("request_id"));
        }
        if self.kind == Kind::Media && self.card.is_some() {
            return Err(ValidationError::new("card"));
        }
        Ok(())
    }
}

/// A decoded `budget.verdict`, with or without an estimate.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum VerdictAsk {
    Priced(VerdictRequest),
    Unpriced(UnpricedVerdictRequest),
}

/// Decode and validate `budget.verdict` params for an owner that lists
/// `budget-unpriced/v1`. A present `est_cost_nanos`, `null` included, is read
/// by [`validate_verdict_request`]; only a missing one is an unknown price.
///
/// The result can carry a `hold_id`. An owner that doesn't list
/// `budget-unpriced-extend/v1` must refuse it as malformed, naming `hold_id`.
pub fn decode_verdict_ask(params: &Value) -> Result<VerdictAsk, ValidationError> {
    let members = params
        .as_object()
        .ok_or_else(|| ValidationError::new("params"))?;
    if members.contains_key("est_cost_nanos") {
        return validate_verdict_request(params).map(VerdictAsk::Priced);
    }
    for field in members.keys() {
        match field.as_str() {
            "request_id" | "kind" | "agent_id" | "project_id" | "credential_id" | "decision_id"
            | "hold_id" | "card" => {}
            _ => return Err(ValidationError::new(field)),
        }
    }
    let request = UnpricedVerdictRequest {
        request_id: required(members, "request_id")?,
        kind: required(members, "kind")?,
        agent_id: optional(members, "agent_id")?,
        project_id: optional(members, "project_id")?,
        credential_id: optional(members, "credential_id")?,
        decision_id: optional(members, "decision_id")?,
        hold_id: optional(members, "hold_id")?,
        card: optional(members, "card")?,
    };
    request.validate()?;
    Ok(VerdictAsk::Unpriced(request))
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

    pub(crate) fn field(field: impl Into<String>) -> Self {
        Self::new(field)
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
/// prior verdicts by request id. Only the owner can tell whether a `hold_id`
/// refers to a hold originally placed for a request with `media.use: "alfonso"`.
pub fn validate_verdict_request(params: &Value) -> Result<VerdictRequest, ValidationError> {
    let members = params
        .as_object()
        .ok_or_else(|| ValidationError::new("params"))?;
    for field in members.keys() {
        match field.as_str() {
            "request_id" | "kind" | "est_cost_nanos" | "max_cost_nanos" | "agent_id"
            | "project_id" | "credential_id" | "decision_id" | "hold_id" | "media" | "card"
            | "est_covers" => {}
            _ => return Err(ValidationError::new(field)),
        }
    }
    // Without this, a missing estimate would be named instead of the member that needs one.
    if members.contains_key("est_covers") && !members.contains_key("est_cost_nanos") {
        return Err(ValidationError::new("est_covers"));
    }
    let request_id = required(members, "request_id")?;
    let kind = required(members, "kind")?;
    let est_cost_nanos = required(members, "est_cost_nanos")?;
    let max_cost_nanos = optional(members, "max_cost_nanos")?;
    let media = members
        .get("media")
        .map(|value| parse_media(kind, value))
        .transpose()?;
    let request = VerdictRequest {
        request_id,
        kind,
        est_cost_nanos,
        max_cost_nanos,
        agent_id: optional(members, "agent_id")?,
        project_id: optional(members, "project_id")?,
        credential_id: optional(members, "credential_id")?,
        decision_id: optional(members, "decision_id")?,
        hold_id: optional(members, "hold_id")?,
        media,
        card: optional(members, "card")?,
        est_covers: optional(members, "est_covers")?,
    };
    request.validate()?;
    Ok(request)
}

fn parse_media(kind: Kind, value: &Value) -> Result<MediaSpend, ValidationError> {
    if kind != Kind::Media {
        return Err(ValidationError::new("media"));
    }
    let members = value
        .as_object()
        .ok_or_else(|| ValidationError::new("media"))?;
    let parse = || {
        for field in members.keys() {
            match field.as_str() {
                "kind" | "use" | "provider" | "model" | "output" => {}
                _ => return Err(ValidationError::new(field)),
            }
        }
        Ok(MediaSpend {
            kind: required(members, "kind")?,
            media_use: required(members, "use")?,
            provider: required(members, "provider")?,
            model: required(members, "model")?,
            output: required(members, "output")?,
        })
    };
    parse().map_err(|error| ValidationError::new(format!("media.{}", error.field)))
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
