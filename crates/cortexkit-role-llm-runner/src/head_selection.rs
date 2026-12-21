//! Admission of a durable model and default tier for subsequent runs.

use serde::{Deserialize, Serialize};
use serde_json::Value;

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
