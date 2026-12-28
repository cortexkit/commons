//! Send a proved undelivered message again on the session's chosen model (§9.39).
//!
//! Call [`decode`] before decoding ordinary `session.send` params. The selected
//! form stays separate from [`crate::send::SendRequest`] so a legacy delivery
//! helper can never interpret it as `queue`.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::{
    capabilities::SELECTED_TURN,
    errors,
    head_selection::PlanModel,
    send::{states, SendReply, DELIVERY_FIELD},
    send_status::SEND_ID_FIELD,
    service_tier::{self, TierProblem},
};

pub const REPLACES_FIELD: &str = "replaces";
const MODEL: &str = "model";
const TIER: &str = "service_tier";

/// Identifies the earlier send in this session and sender's namespace.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Replaces {
    pub send_id: String,
}

impl Replaces {
    pub fn new(send_id: impl Into<String>) -> Self {
        Self {
            send_id: send_id.into(),
        }
    }
}

/// Validated selected-turn members, with the original send params preserved.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(try_from = "Map<String, Value>", into = "Map<String, Value>")]
pub struct Request {
    params: Map<String, Value>,
    send_id: String,
    model: PlanModel,
    replaces: Replaces,
}

impl Request {
    pub fn send_id(&self) -> &str {
        &self.send_id
    }

    pub fn model(&self) -> &PlanModel {
        &self.model
    }

    pub fn replaces(&self) -> &Replaces {
        &self.replaces
    }

    /// Full wire params for ordinary content, admission and runner-specific checks.
    /// This still includes `delivery: "selected_turn"`.
    pub fn params(&self) -> &Map<String, Value> {
        &self.params
    }
}

impl TryFrom<Map<String, Value>> for Request {
    type Error = Refusal;

    fn try_from(params: Map<String, Value>) -> Result<Self, Self::Error> {
        let invalid = |field| Refusal::InvalidParams { field };
        if !is_selected(&params) {
            return Err(invalid(DELIVERY_FIELD));
        }
        let send_id = params
            .get(SEND_ID_FIELD)
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| invalid(SEND_ID_FIELD))?
            .to_owned();
        let raw_model = params.get(MODEL).ok_or_else(|| invalid(MODEL))?;
        if raw_model.get(TIER).is_some() {
            return Err(invalid("model.service_tier"));
        }
        let mut model: PlanModel =
            serde_json::from_value(raw_model.clone()).map_err(|_| invalid(MODEL))?;
        if model.provider.is_empty() || model.model.is_empty() {
            return Err(invalid(MODEL));
        }
        let replaces: Replaces = serde_json::from_value(
            params
                .get(REPLACES_FIELD)
                .cloned()
                .ok_or_else(|| invalid(REPLACES_FIELD))?,
        )
        .map_err(|_| invalid(REPLACES_FIELD))?;
        if replaces.send_id.is_empty() {
            return Err(invalid(REPLACES_FIELD));
        }
        model.service_tier =
            service_tier::parse_request(params.get(TIER)).map_err(Refusal::Tier)?;
        for field in ["plan", crate::delivery_order::TEMPLATE_FIELD] {
            if params.contains_key(field) {
                return Err(invalid(field));
            }
        }
        Ok(Self {
            params,
            send_id,
            model,
            replaces,
        })
    }
}

impl From<Request> for Map<String, Value> {
    fn from(request: Request) -> Self {
        request.params
    }
}

fn is_selected(params: &Map<String, Value>) -> bool {
    params.get(DELIVERY_FIELD).and_then(Value::as_str) == Some(SELECTED_TURN)
}

/// `Ok(None)` leaves the request to ordinary send decoding and checks, including
/// validation of ordered delivery lists. A selected turn counts as `idle_start`
/// for delivery grants; the runner checks the grant separately.
pub fn decode(params: &Map<String, Value>, declared: bool) -> Result<Option<Request>, Refusal> {
    if !is_selected(params) {
        return Ok(None);
    }
    if !declared {
        return Err(Refusal::DeliveryUnsupported);
    }
    Request::try_from(params.clone()).map(Some)
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refusal {
    InvalidParams { field: &'static str },
    Tier(TierProblem),
    DeliveryUnsupported,
    SendIdReuse { field: String },
    ReplacedSendUnproven { send_id: String },
    SelectionChanged,
}

impl Refusal {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidParams { .. } | Self::Tier(_) => errors::INVALID_PARAMS,
            Self::DeliveryUnsupported => errors::DELIVERY_UNSUPPORTED,
            Self::SendIdReuse { .. } => errors::SEND_ID_REUSE,
            Self::ReplacedSendUnproven { .. } => errors::REPLACED_SEND_UNPROVEN,
            Self::SelectionChanged => errors::SELECTION_CHANGED,
        }
    }

    pub fn detail(&self) -> Option<Value> {
        match self {
            Self::InvalidParams { field } => Some(json!({ "field": field })),
            Self::Tier(problem) => Some(problem.detail()),
            Self::DeliveryUnsupported => {
                Some(crate::send::delivery_unsupported_detail(SELECTED_TURN))
            }
            Self::SendIdReuse { field } => Some(json!({ "field": field })),
            Self::ReplacedSendUnproven { send_id } => Some(json!({ "send_id": send_id })),
            Self::SelectionChanged => None,
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())?;
        if let Some(detail) = self.detail() {
            write!(f, ": {detail}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Refusal {}

/// Compare against the durable choice at admission and again before dispatch.
/// No choice never matches; an omitted tier means standard, not inheritance.
pub fn selection_matches(requested: &PlanModel, current: Option<&PlanModel>) -> bool {
    current == Some(requested)
}

/// Identity from the runner's record, not from request params.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RecordedSend<'a> {
    pub session: &'a str,
    pub sender: &'a str,
    pub send_id: &'a str,
}

impl<'a> RecordedSend<'a> {
    pub fn new(session: &'a str, sender: &'a str, send_id: &'a str) -> Self {
        Self {
            session,
            sender,
            send_id,
        }
    }
}

/// What the lasting record establishes about the old send's start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StartEvidence {
    /// The send never started or reached either a host or a model.
    NeverStarted,
    Started,
    Unknown,
}

/// Positive proof bound to a specific send, session and sender.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UndeliveredProof<'a>(RecordedSend<'a>);

impl<'a> UndeliveredProof<'a> {
    /// `finished` without `delivered` is not proof, even with a run error.
    pub fn from_receipt(send: RecordedSend<'a>, receipt: &SendReply) -> Option<Self> {
        (receipt.state == states::NOT_DELIVERED && receipt.delivered.is_none())
            .then_some(Self(send))
    }

    /// Supply facts from the same durable record. A missing start marker alone
    /// is not `NeverStarted`: the record must establish that it never went out.
    pub fn from_queued_refusal(
        send: RecordedSend<'a>,
        was_queued: bool,
        recorded_refusal: Option<&str>,
        start: StartEvidence,
    ) -> Option<Self> {
        (was_queued
            && recorded_refusal.is_some_and(|code| !code.is_empty())
            && start == StartEvidence::NeverStarted)
            .then_some(Self(send))
    }
}

/// The request previously accepted for this ID in the applicable session and
/// send-id namespace. Any ordinary send with that ID conflicts in `delivery`.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum KnownRequest<'a> {
    Ordinary,
    Selected {
        request: &'a Request,
        sender: &'a str,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Decision {
    Accept,
    /// Answer with the send's current receipt; do not write or start it again.
    KnownSend,
}

/// Check ID, old-send proof and current selection in that order. Run inside
/// the same transaction as the acceptance, using the attested sender and bound
/// session. A refusal must not be stored.
pub fn check(
    request: &Request,
    session: &str,
    sender: &str,
    known: Option<KnownRequest<'_>>,
    proof: Option<UndeliveredProof<'_>>,
    current: Option<&PlanModel>,
) -> Result<Decision, Refusal> {
    if let Some(known) = known {
        let changed = match known {
            KnownRequest::Ordinary => Some(DELIVERY_FIELD),
            KnownRequest::Selected {
                request: accepted,
                sender: original_sender,
            } => {
                if request.send_id != accepted.send_id {
                    Some(SEND_ID_FIELD)
                } else if sender != original_sender {
                    Some("sender")
                } else if request.model != accepted.model {
                    Some(MODEL)
                } else if request.replaces != accepted.replaces {
                    Some(REPLACES_FIELD)
                } else {
                    different_payload_field(&request.params, &accepted.params)
                }
            }
        };
        return match changed {
            Some(field) => Err(Refusal::SendIdReuse {
                field: field.into(),
            }),
            None => Ok(Decision::KnownSend),
        };
    }
    let replaced = request.replaces.send_id.as_str();
    if replaced == request.send_id
        || proof.map(|proof| proof.0) != Some(RecordedSend::new(session, sender, replaced))
    {
        return Err(Refusal::ReplacedSendUnproven {
            send_id: replaced.into(),
        });
    }
    if !selection_matches(&request.model, current) {
        return Err(Refusal::SelectionChanged);
    }
    Ok(Decision::Accept)
}

fn different_payload_field<'a>(
    a: &'a Map<String, Value>,
    b: &'a Map<String, Value>,
) -> Option<&'a str> {
    a.keys().chain(b.keys()).map(String::as_str).find(|key| {
        !matches!(*key, MODEL | TIER | crate::delivery_order::EXPIRES_AT_FIELD)
            && a.get(*key) != b.get(*key)
    })
}

#[cfg(test)]
mod tests;
