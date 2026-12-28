//! Admission of a durable model and default tier for subsequent runs.

use cortexkit_causes::Causes;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    capabilities,
    describe::RoleDescribe,
    service_tier::{check_send_for_provider, ServiceTier, TierProblem},
};

pub const UNSUPPORTED_TIER: &str = "unsupported_tier";
pub const UNSUPPORTED_MODEL: &str = "unsupported_model";

/// The strict `plan.model` member, not a description of a running run.
/// An omitted tier means standard, and equality compares that effective tier.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct PlanModel {
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<ServiceTier>,
}

impl PartialEq for PlanModel {
    fn eq(&self, other: &Self) -> bool {
        self.provider == other.provider
            && self.model == other.model
            && self.variant == other.variant
            && self.service_tier.unwrap_or_default() == other.service_tier.unwrap_or_default()
    }
}

impl Eq for PlanModel {}

impl PlanModel {
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
            variant: None,
            service_tier: None,
        }
    }

    pub fn with_variant(mut self, variant: impl Into<String>) -> Self {
        self.variant = Some(variant.into());
        self
    }

    pub fn with_service_tier(mut self, tier: ServiceTier) -> Self {
        self.service_tier = Some(tier);
        self
    }
}

/// When the session's selection is meant to reach a model request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ModelFrom {
    NextStep,
    #[default]
    NextRun,
}

pub(crate) fn valid_model_basis(basis: &str) -> bool {
    !basis.is_empty() && basis.chars().take(201).count() <= 200
}

/// Decide the moment of an accepted refresh. Supply a current basis only
/// for a running run that follows the session. A refresh with no model
/// leaves the prior selection and its moment alone.
pub fn effective_model_from(
    requested: Option<ModelFrom>,
    basis: Option<&str>,
    current_basis: Option<&str>,
    model: Option<&PlanModel>,
    latest_plan_model: Option<&PlanModel>,
    previous: ModelFrom,
) -> ModelFrom {
    match requested {
        Some(ModelFrom::NextStep) if basis.is_some() && basis == current_basis => {
            ModelFrom::NextStep
        }
        Some(_) => ModelFrom::NextRun,
        None if model.is_none() || model == latest_plan_model => previous,
        None => ModelFrom::NextRun,
    }
}

/// The running selection and the moment at which the accepted choice counts.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ModelChange {
    #[serde(deserialize_with = "read_model")]
    pub running: PlanModel,
    pub from: ModelFrom,
    pub since_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<ModelChangeFailure>,
}

impl ModelChange {
    pub fn new(running: PlanModel, from: ModelFrom, since_ms: u64) -> Self {
        Self {
            running,
            from,
            since_ms,
            failed: None,
        }
    }

    pub fn with_failed(mut self, failed: ModelChangeFailure) -> Self {
        self.from = ModelFrom::NextRun;
        self.failed = Some(failed);
        self
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ModelChangeFailure {
    pub at_ms: u64,
    pub causes: Causes,
}

// Causes compare by JSON values, which have reflexive equality.
impl Eq for ModelChangeFailure {}

impl ModelChangeFailure {
    pub fn new(at_ms: u64, causes: Causes) -> Self {
        Self { at_ms, causes }
    }
}

pub(crate) fn read_optional<'de, D, T>(decoder: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = Option::<Value>::deserialize(decoder)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

/// Reply model objects have the plan shape, but readers ignore new members.
pub(crate) fn read_model<'de, D: serde::Deserializer<'de>>(
    decoder: D,
) -> Result<PlanModel, D::Error> {
    #[derive(Deserialize)]
    struct Selection {
        provider: String,
        model: String,
        variant: Option<String>,
        #[serde(default, deserialize_with = "read_optional")]
        service_tier: Option<ServiceTier>,
    }
    let Selection {
        provider,
        model,
        variant,
        service_tier,
    } = Selection::deserialize(decoder)?;
    Ok(PlanModel {
        provider,
        model,
        variant,
        service_tier,
    })
}

/// Strict parameters of `session.model_change_costs`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ModelChangeCostsRequest {
    pub model: PlanModel,
}

impl ModelChangeCostsRequest {
    pub fn new(model: PlanModel) -> Self {
        Self { model }
    }
}

/// The selections and costs as reported by `session.model_change_costs`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ModelChangeCosts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basis: Option<String>,
    #[serde(deserialize_with = "read_model")]
    pub current: PlanModel,
    #[serde(deserialize_with = "read_model")]
    pub model: PlanModel,
    pub ask: bool,
    pub next_step: Vec<ModelCost>,
    pub next_run: Vec<ModelCost>,
}

impl ModelChangeCosts {
    /// Costs without a running run that follows this session.
    pub fn new(
        current: PlanModel,
        model: PlanModel,
        next_step: Vec<ModelCost>,
        next_run: Vec<ModelCost>,
    ) -> Self {
        Self {
            run_id: None,
            basis: None,
            current,
            model,
            ask: false,
            next_step,
            next_run,
        }
    }

    /// Set the run and its basis together and decide whether to ask the person.
    pub fn with_running_run(
        mut self,
        run_id: impl Into<String>,
        basis: impl Into<String>,
        fact_unknown: bool,
    ) -> Self {
        self.run_id = Some(run_id.into());
        self.basis = Some(basis.into());
        self.ask = fact_unknown || !self.next_step.is_empty();
        self
    }

    /// An omitted fact does not appear on the wire, so either `ask` value
    /// is meaningful for a following run with no listed next-step costs.
    pub fn ask_consistent(&self) -> bool {
        match (&self.run_id, &self.basis) {
            (None, None) => !self.ask,
            (Some(_), Some(basis)) => {
                valid_model_basis(basis) && (self.ask || self.next_step.is_empty())
            }
            _ => false,
        }
    }
}

pub mod model_cost_codes {
    pub const REASONING_LOST: &str = "reasoning_lost";
    pub const TURN_REASONING_LOST: &str = "turn_reasoning_lost";
    pub const CACHE_LOST: &str = "cache_lost";
    pub const TOO_LONG: &str = "too_long";
    pub const ATTACHMENTS_UNREADABLE: &str = "attachments_unreadable";
    pub const EFFORT_REPLACED: &str = "effort_replaced";
    pub const UNAVAILABLE: &str = "unavailable";
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ModelCost {
    pub code: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub values: Map<String, Value>,
}

impl ModelCost {
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            values: Map::new(),
        }
    }

    pub fn with_values(mut self, values: Map<String, Value>) -> Self {
        self.values = values;
        self
    }

    pub fn tokens_at_most(&self) -> Option<u64> {
        self.value(model_cost_codes::CACHE_LOST, "tokens_at_most")?
            .as_u64()
    }

    pub fn tokens(&self) -> Option<u64> {
        self.value(model_cost_codes::TOO_LONG, "tokens")?.as_u64()
    }

    pub fn limit_tokens(&self) -> Option<u64> {
        self.value(model_cost_codes::TOO_LONG, "limit_tokens")?
            .as_u64()
    }

    pub fn pictures(&self) -> Option<u64> {
        self.value(model_cost_codes::ATTACHMENTS_UNREADABLE, "pictures")?
            .as_u64()
    }

    pub fn documents(&self) -> Option<u64> {
        self.value(model_cost_codes::ATTACHMENTS_UNREADABLE, "documents")?
            .as_u64()
    }

    pub fn effort_from(&self) -> Option<&str> {
        self.value(model_cost_codes::EFFORT_REPLACED, "from")?
            .as_str()
    }

    pub fn effort_to(&self) -> Option<&str> {
        self.value(model_cost_codes::EFFORT_REPLACED, "to")?
            .as_str()
    }

    pub fn causes(&self) -> Option<Causes> {
        if self.code != model_cost_codes::UNAVAILABLE {
            return None;
        }
        Causes::from_object(&Value::Object(self.values.clone()))
    }

    fn value(&self, code: &str, key: &str) -> Option<&Value> {
        (self.code == code).then(|| self.values.get(key)).flatten()
    }
}

/// An `invalid_params` refusal, emitted before accepting or writing the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PlanModelProblem {
    Malformed,
    UnsupportedTier,
    UnsupportedModel,
}

impl PlanModelProblem {
    pub fn detail(self) -> Value {
        match self {
            Self::Malformed => serde_json::json!({"field": "plan.model"}),
            Self::UnsupportedTier => serde_json::json!({
                "field": "plan.model.service_tier", "reason": UNSUPPORTED_TIER
            }),
            Self::UnsupportedModel => serde_json::json!({
                "field": "plan.model", "reason": UNSUPPORTED_MODEL
            }),
        }
    }
}

/// Check a raw plan before accepting a refresh or a session-creating send.
/// `route` resolves the runner's selectable model to its wire API; `None`
/// means the host cannot select or serve it. Resolution must not write state.
/// Unknown plan members, including `model` without the group, remain ignored.
/// Provider tier support is checked against the selected model's provider id.
pub fn check_plan(
    plan: &Value,
    describe: &RoleDescribe,
    route: impl FnOnce(&PlanModel) -> Option<String>,
) -> Result<Option<PlanModel>, PlanModelProblem> {
    check_plan_with_route(plan, describe, |model| {
        route(model).map(|wire| (None, wire))
    })
}

/// Like [`check_plan`], but resolve both the actual account provider id and the
/// wire API when the account provider can differ from `plan.model.provider`.
pub fn check_plan_for_provider(
    plan: &Value,
    describe: &RoleDescribe,
    route: impl FnOnce(&PlanModel) -> Option<(String, String)>,
) -> Result<Option<PlanModel>, PlanModelProblem> {
    check_plan_with_route(plan, describe, |model| {
        route(model).map(|(provider, wire)| (Some(provider), wire))
    })
}

fn check_plan_with_route(
    plan: &Value,
    describe: &RoleDescribe,
    route: impl FnOnce(&PlanModel) -> Option<(Option<String>, String)>,
) -> Result<Option<PlanModel>, PlanModelProblem> {
    if !describe.declares(capabilities::HEAD_SELECTION) {
        return Ok(None);
    }
    let Some(value) = plan.get("model") else {
        return Ok(None);
    };
    let mut shape = value.clone();
    if let Some(object) = shape.as_object_mut() {
        object.remove("service_tier");
    }
    let mut model: PlanModel =
        serde_json::from_value(shape).map_err(|_| PlanModelProblem::Malformed)?;
    model.service_tier = match value.get("service_tier") {
        None | Some(Value::Null) => None,
        Some(Value::String(tier)) => {
            Some(ServiceTier::parse(tier).ok_or(PlanModelProblem::UnsupportedTier)?)
        }
        Some(_) => return Err(PlanModelProblem::Malformed),
    };
    let (account_provider, wire) = route(&model).ok_or(PlanModelProblem::UnsupportedModel)?;
    let account_provider = account_provider.as_deref().unwrap_or(&model.provider);
    check_send_for_provider(model.service_tier, None, account_provider, &wire, describe)
        .map_err(|_| PlanModelProblem::UnsupportedTier)?;
    Ok(Some(model))
}

/// Joining sends inherit the running run, never a newly refreshed default.
/// Pass the latest recorded selection, including any default-tier fallback
/// from a host switch, rather than the original frozen plan's model member.
/// Without a plan there is no provider id for a provider-scoped lookup.
pub fn check_send_tier(
    requested: Option<ServiceTier>,
    running: Option<ServiceTier>,
    plan: Option<&PlanModel>,
    wire: &str,
    describe: &RoleDescribe,
) -> Result<ServiceTier, TierProblem> {
    let account_provider = plan.map_or("", |model| model.provider.as_str());
    check_send_tier_for_provider(requested, running, plan, account_provider, wire, describe)
}

/// Like [`check_send_tier`], but check the actual account provider rather than
/// relying on the provider recorded in the plan.
pub fn check_send_tier_for_provider(
    requested: Option<ServiceTier>,
    running: Option<ServiceTier>,
    plan: Option<&PlanModel>,
    account_provider: &str,
    wire: &str,
    describe: &RoleDescribe,
) -> Result<ServiceTier, TierProblem> {
    let requested = requested.or_else(|| {
        (running.is_none() && describe.declares(capabilities::HEAD_SELECTION))
            .then(|| plan.and_then(|model| model.service_tier))
            .flatten()
    });
    check_send_for_provider(requested, running, account_provider, wire, describe)
}
