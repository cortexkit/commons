use std::collections::{BTreeMap, BTreeSet};

use super::{check_send, ServiceTier, ServiceTiers, Support, TierProblem, WIRE_APIS};
use crate::{
    capabilities,
    describe::RoleDescribe,
    serves::{valid_provider, MAX_PROVIDER_ENTRIES},
};

/// Non-standard tier support by exact account provider id, then by wire API.
pub type ProviderServiceTiers = BTreeMap<String, ServiceTiers>;

/// Validate the provider ids, wire APIs, and non-standard levels. Empty maps
/// are valid; the served policy is constrained by [`super::Served`].
pub fn check_service_tiers_by_provider(tiers: &ProviderServiceTiers) -> Result<(), &'static str> {
    if tiers.len() > MAX_PROVIDER_ENTRIES {
        return Err("too_many_providers");
    }
    for (provider, tiers) in tiers {
        if !valid_provider(provider) {
            return Err("invalid_provider");
        }
        for (wire, support) in tiers {
            if !WIRE_APIS.contains(&wire.as_str()) {
                return Err("unknown_wire_api");
            }
            if support.levels.is_empty() {
                return Err("empty_levels");
            }
            let mut seen = BTreeSet::new();
            for level in &support.levels {
                if level.is_standard() {
                    return Err("standard_implied");
                }
                if !seen.insert(level) {
                    return Err("duplicate_level");
                }
            }
        }
    }
    Ok(())
}

fn legacy_service_tiers(describe: &RoleDescribe) -> Option<&ServiceTiers> {
    describe
        .declares(capabilities::SERVICE_TIER)
        .then_some(describe.service_tiers.as_ref())
        .flatten()
}

/// Find the declared non-standard support for the exact account provider and
/// wire. Without a provider map, use the legacy wire-only declaration.
pub fn support_for_provider<'a>(
    describe: &'a RoleDescribe,
    account_provider: &str,
    wire: &str,
) -> Option<&'a Support> {
    let legacy = legacy_service_tiers(describe)?;
    match &describe.service_tiers_by_provider {
        Some(providers) if valid_provider(account_provider) => {
            providers.get(account_provider)?.get(wire)
        }
        Some(_) => None,
        None => legacy.get(wire),
    }
}

/// Check the exact effective tier for the account and wire before dispatch.
/// Joining sends inherit the running tier and cannot change it.
pub fn check_send_for_provider(
    requested: Option<ServiceTier>,
    running: Option<ServiceTier>,
    account_provider: &str,
    wire: &str,
    describe: &RoleDescribe,
) -> Result<ServiceTier, TierProblem> {
    if describe.service_tiers_by_provider.is_none() {
        return check_send(requested, running, wire, legacy_service_tiers(describe));
    }
    if let (Some(requested), Some(running)) = (requested, running) {
        if requested != running {
            return Err(TierProblem::RunTierFixed);
        }
    }
    let tier = requested.or(running).unwrap_or_default();
    if !tier.is_standard()
        && !support_for_provider(describe, account_provider, wire)
            .is_some_and(|support| support.levels.contains(&tier))
    {
        return Err(TierProblem::UnsupportedTier);
    }
    Ok(tier)
}
